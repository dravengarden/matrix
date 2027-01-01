//! Old questions of a worker with a long history. The link asks for them on
//! each of its events, and the ledger serves everybody else meanwhile.
use super::*;
use machine_link::{Ledger as _, View};
use std::time::Duration;

/// How often somebody else had the ledger while `ask` ran, and for how long
/// one of them waited at most.
fn beside<T: Send>(db: &Journal, ask: impl FnOnce() -> T + Send) -> Result<(T, u32, Duration)> {
    let done = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|threads| {
        let other = threads.spawn(|| -> Result<_> {
            let (mut turns, mut longest) = (0, Duration::ZERO);
            while !done.load(std::sync::atomic::Ordering::Acquire) {
                let start = std::time::Instant::now();
                db.write_with(|_| Ok(()))?;
                longest = longest.max(start.elapsed());
                turns += 1;
                std::thread::sleep(Duration::from_micros(50));
            }
            Ok((turns, longest))
        });
        let answer = ask();
        done.store(true, std::sync::atomic::Ordering::Release);
        let (turns, longest) = other.join().unwrap()?;
        Ok((answer, turns, longest))
    })
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn old_questions_of_a_long_history_hold_up_nobody() -> Result<()> {
    let events: u64 = std::env::var("QUESTIONS_EVENTS").map_or(Ok(60_000), |n| n.parse())?;
    let root = tempfile::tempdir()?;
    let db = Journal::create(&root.path().join("db"), &root.path().join("stamp"))?;
    Joined::install_events(&db)?;
    let service = fixture_service(db.clone(), catalog().await?, "fixture".into());
    let mut view = View::new(session("n-a", Some("w"))).unwrap();
    view.position = events;
    let put = |tx: &rusqlite::Transaction<'_>, view: &View| -> Result<()> {
        tx.execute(
            "INSERT OR REPLACE INTO link_views VALUES('n-a',?)",
            [serde_json::to_vec(view)?],
        )?;
        Ok(())
    };
    // Turns of 1,000 events. Only the first one asked, and ended unanswered.
    db.write_with(|tx| {
        put(tx, &view)?;
        tx.execute("INSERT INTO transcript_heads VALUES('n-a','w',?1,?1,?1,0)", [events])?;
        let last = events + 3;
        tx.execute(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<?1)
             INSERT INTO transcript_events SELECT 'n-a','w',i,json_object('frame',json_object('event',CASE
               WHEN i%1000=1 THEN json_object('event','turn_started','turn_id','t'||(i/1000))
               WHEN i%1000=0 THEN json_object('event','turn_ended','turn_id','t'||(i/1000-1))
               WHEN i=2 THEN json_object('event','permission_request','request_id','old')
               ELSE json_object('event','text','text',hex(zeroblob(100))) END)) FROM n",
            [last],
        )?;
        tx.execute("INSERT INTO transcript_numbers SELECT session,epoch,seq,seq FROM transcript_events", [])?;
        tx.execute("INSERT INTO service_begin SELECT 't'||(seq/1000),'n-a','w',seq FROM transcript_events WHERE seq%1000=1", [])?;
        tx.execute("INSERT INTO service_end SELECT 't'||(seq/1000-1),'n-a','w',seq FROM transcript_events WHERE seq%1000=0", [])?;
        Ok(())
    })?;
    let line = account::adapter(db.clone(), service, Store::default());
    let old = ["old".to_owned()];
    let never = ["never asked".to_owned()];
    // The first answer reads the history, in some 30 pages.
    let start = std::time::Instant::now();
    let (answer, first, longest) = beside(&db, || line.questions_ended(&view, &old))?;
    println!(
        "{events} events: {:?}, others {first} times, waited {longest:?}",
        start.elapsed()
    );
    assert!(answer.unwrap());
    let start = std::time::Instant::now();
    assert!(!line.questions_ended(&view, &never).unwrap());
    println!("never asked: {:?}", start.elapsed());
    // What was read stays known. Each further event is read alone.
    for _ in 0..3 {
        view.position += 1;
        db.write_with(|tx| put(tx, &view))?;
        let start = std::time::Instant::now();
        assert!(line.questions_ended(&view, &old).unwrap());
        println!("one more event: {:?}", start.elapsed());
    }
    // A service that has just started, with the ledger to itself.
    let service = fixture_service(db.clone(), catalog().await?, "fixture".into());
    let line = account::adapter(db, service, Store::default());
    let start = std::time::Instant::now();
    assert!(line.questions_ended(&view, &old).unwrap());
    println!("alone: {:?}", start.elapsed());
    assert!(first >= 10, "others had the ledger only {first} times");
    Ok(())
}
