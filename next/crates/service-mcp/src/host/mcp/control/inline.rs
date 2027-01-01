//! `wait_ms_before_async`: the answer waits for the end of the watched turn.
use super::{Door, Value, ok, view};
use crate::join::control::inline::Offered;
use std::{
    collections::BTreeMap,
    sync::{Mutex, PoisonError},
    time::Duration,
};
use tokio::time::Instant;

/// The longest wait, for every provider that has these tools.
pub(crate) const LIMIT_MS: u64 = 60_000;
const POLL: Duration = Duration::from_millis(100);
/// So long after the answer its arrival can be confirmed.
const HANDOFF: Duration = Duration::from_secs(15);

const LONGEST: Duration = Duration::from_secs(24 * 60 * 60);

/// The answers whose arrival nobody has confirmed yet.
static OFFERED: Mutex<BTreeMap<(String, String), (Instant, Offered)>> = Mutex::new(BTreeMap::new());

/// The end of the wait, counted from the start of the call.
pub(super) fn until(input: &Value, notifies: bool, agreed: Option<u64>) -> Option<Instant> {
    let asked = input["wait_ms_before_async"].as_u64()?;
    let ms = asked.min(agreed.unwrap_or(0)).min(LIMIT_MS);
    (ms > 0 && notifies).then(|| Instant::now() + Duration::from_millis(ms))
}

/// The receipt with the result, if the message ended in time.
pub(super) async fn wait(
    door: &Door,
    operation: &str,
    watch: &str,
    until: Instant,
) -> Option<Value> {
    let caller = &door.binding.launch.session_id;
    let offered = loop {
        // The write already has a receipt and a durable watch. Return that
        // receipt during drain and leave the notice owed. Never submit again.
        if door.peers.upgrade().is_none_or(|peers| peers.stopping()) {
            return None;
        }
        // What cannot be read now may be read in the next round.
        if let Ok(Some(offered)) = door.root.inline_result(operation, watch) {
            break offered;
        }
        if Instant::now() >= until {
            return None;
        }
        tokio::time::sleep_until(until.min(Instant::now() + POLL)).await;
    };
    let mut all = OFFERED.lock().unwrap_or_else(PoisonError::into_inner);
    all.retain(|_, (at, _)| at.elapsed() < HANDOFF);
    all.insert(
        (caller.clone(), operation.to_owned()),
        (Instant::now(), offered),
    );
    drop(all);
    let (_, receipt) = door.root.operation(caller, operation).ok()??;
    Some(ok(view(receipt)))
}

/// The worker wrote the answer to its agent. The notice is only dropped when
/// that agent goes on with its turn.
pub(in super::super) fn handed_over(door: &Door, operation: &str) {
    let key = (door.binding.launch.session_id.clone(), operation.to_owned());
    let found = OFFERED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(&key);
    let Some((_, offered)) = found.filter(|(at, _)| at.elapsed() < HANDOFF) else {
        return;
    };
    let root = door.root.clone();
    tokio::spawn(async move {
        // The notice leaves the state `owed` at the latest with the turn.
        let end = Instant::now() + LONGEST;
        while Instant::now() < end && !root.inline_seen(&offered).unwrap_or(false) {
            tokio::time::sleep(POLL * 3).await;
        }
    });
}
