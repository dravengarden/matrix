//! The ledger never holds up the network. Its calls leave the network thread
//! here, and a call over its limit is told.
use ledger::{Journal, Over, Slowest};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tokio::runtime::{Builder, Handle, Runtime, RuntimeFlavor};

/// One thread polls all tasks, as the code expects. While a ledger call runs
/// on it, another takes over the rest. Tasks overlap there only.
pub fn runtime() -> std::io::Result<Runtime> {
    aside::step_aside(leave);
    Builder::new_multi_thread()
        .worker_threads(1)
        // As much as the first thread of a process has.
        .thread_stack_size(8 << 20)
        .enable_all()
        // The unit allows 512 tasks. Further work waits instead of failing.
        .max_blocking_threads(256)
        .build()
}

fn leave(work: &mut dyn FnMut()) {
    match Handle::try_current() {
        Ok(now) if now.runtime_flavor() == RuntimeFlavor::MultiThread => {
            tokio::task::block_in_place(work);
        }
        _ => work(),
    }
}

/// File and line of the call, without the directories.
fn place(at: &std::panic::Location<'_>) -> String {
    let file = at.file();
    let file = file.split_once("/src/").map_or(file, |(_, rest)| rest);
    format!("{file}:{}", at.line())
}

fn ms(time: Duration) -> u64 {
    u64::try_from(time.as_millis()).unwrap_or(u64::MAX)
}

/// One line of the log a minute at most.
pub(super) fn tell(db: &Journal, timings: Option<timings::Timings>) {
    let next = AtomicU64::new(0);
    db.on_strain(move |over: &Over| {
        let at = place(over.place);
        if let Some(timings) = &timings {
            timings.ledger(&at, over.writes, over.waited, over.held);
        }
        let now = timings::now_ms();
        let due = next.load(Ordering::Relaxed);
        if now >= due
            && (next.compare_exchange(due, now + 60_000, Ordering::Relaxed, Ordering::Relaxed))
                .is_ok()
        {
            eprintln!(
                "ledger call over its limit at {at}: waited {} ms, {} {} ms",
                ms(over.waited),
                if over.writes { "wrote" } else { "read" },
                ms(over.held)
            );
        }
    });
}

/// For health: the longest since the start, and how many were too long.
pub(super) fn report(db: &Journal) -> serde_json::Value {
    let all = db.strain();
    let log = db.log();
    let one = |of: Slowest| serde_json::json!({"ms": ms(of.took), "at": of.place.map(place)});
    serde_json::json!({
        "over_limit": all.over,
        "longest_wait": one(all.wait),
        "longest_write": one(all.write),
        "longest_read": one(all.read),
        "log_bytes": log.bytes,
        "running_read": one(log.read),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    fn ledger() -> (tempfile::TempDir, Journal) {
        let dir = tempfile::tempdir().unwrap();
        let db = Journal::create(&dir.path().join("l"), &dir.path().join("witness")).unwrap();
        (dir, db)
    }

    /// A task that waits for the ledger does not stop the other tasks.
    #[test]
    fn the_network_goes_on_while_a_ledger_call_waits() {
        let (_dir, db) = ledger();
        let runtime = runtime().unwrap();
        let (inside, is_inside) = mpsc::channel();
        let (let_go, go) = mpsc::channel::<()>();
        let holder = {
            let db = db.clone();
            std::thread::spawn(move || {
                db.write_with(|_| {
                    inside.send(()).unwrap();
                    Ok(go.recv()?)
                })
                .unwrap();
            })
        };
        is_inside.recv().unwrap();
        let (ask, asks) = mpsc::channel();
        let waits = runtime.spawn({
            let db = db.clone();
            async move {
                ask.send(()).unwrap();
                db.write_with(|_| Ok(())).unwrap();
            }
        });
        asks.recv().unwrap();
        let (answer, answered) = mpsc::channel();
        runtime.spawn(async move {
            answer.send(()).unwrap();
        });
        // This never comes if the network thread waits, too.
        answered.recv().unwrap();
        assert!(!waits.is_finished());
        let_go.send(()).unwrap();
        runtime.block_on(waits).unwrap();
        holder.join().unwrap();
    }

    /// A lock that is held across a ledger call stops only who needs it.
    #[test]
    fn the_network_goes_on_while_a_lock_waits_for_the_ledger() {
        let (_dir, db) = ledger();
        let runtime = runtime().unwrap();
        let state = std::sync::Arc::new(aside::Mutex::new(0));
        let (inside, is_inside) = mpsc::channel();
        let (let_go, go) = mpsc::channel::<()>();
        let holder = {
            let (db, state) = (db.clone(), state.clone());
            std::thread::spawn(move || {
                let mut held = state.lock().unwrap();
                db.write_with(|_| {
                    inside.send(()).unwrap();
                    Ok(go.recv()?)
                })
                .unwrap();
                *held += 1;
            })
        };
        is_inside.recv().unwrap();
        let (ask, asks) = mpsc::channel();
        let waits = runtime.spawn(async move {
            ask.send(()).unwrap();
            *state.lock().unwrap()
        });
        asks.recv().unwrap();
        let (answer, answered) = mpsc::channel();
        runtime.spawn(async move {
            answer.send(()).unwrap();
        });
        // This never comes if the network thread waits, too.
        answered.recv().unwrap();
        assert!(!waits.is_finished());
        let_go.send(()).unwrap();
        assert_eq!(runtime.block_on(waits).unwrap(), 1);
        holder.join().unwrap();
    }
}
