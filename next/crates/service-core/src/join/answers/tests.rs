use super::*;

/// The one read of the whole history that the pages replace.
const WHOLE: &str = "SELECT EXISTS(SELECT 1
     FROM service_begin b JOIN service_end e USING(session,worker,attempt)
     JOIN transcript_events t ON t.session=b.session AND t.epoch=b.worker AND t.seq=e.position
     JOIN transcript_numbers n ON n.session=b.session AND n.epoch=b.worker
        AND n.seq>b.position AND n.seq<e.position
     JOIN transcript_events q ON q.session=n.session AND q.epoch=n.epoch AND q.seq=n.seq
     WHERE b.session='n-a' AND b.worker='w' AND e.position<=?1
       AND json_extract(t.frame,'$.frame.event.event')='turn_ended'
       AND json_extract(t.frame,'$.frame.event.turn_id')=b.attempt
       AND json_extract(q.frame,'$.frame.event.event')='permission_request'
       AND json_extract(q.frame,'$.frame.event.request_id')=?2)";

struct Dice(u64);
impl Dice {
    fn below(&mut self, n: u64) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 33) % n
    }
}

/// Turns with and without an end, dismissed ones, IDs asked twice, questions
/// outside a turn, and frames the session has not accepted yet.
#[test]
fn pages_answer_as_the_whole_history_did() -> Result<()> {
    let mut seen = [0; 2];
    for seed in 0..6 {
        let root = tempfile::tempdir()?;
        let db = Journal::create(&root.path().join("db"), &root.path().join("stamp"))?;
        Joined::install_events(&db)?;
        let mut dice = Dice(seed);
        let count = 3000 + dice.below(4000);
        let numbered = count - dice.below(40);
        db.write_with(|tx| {
            tx.execute("INSERT INTO transcript_heads VALUES('n-a','w',?1,?2,?2,0)", (numbered, count))?;
            let mut turn: Option<String> = None;
            for seq in 1..=count {
                let event = match (dice.below(40), &turn) {
                    (0..=2, None) => {
                        let id = format!("t{seq}");
                        if seq <= numbered {
                            tx.execute("INSERT INTO service_begin VALUES(?,'n-a','w',?)", (&id, seq))?;
                        }
                        turn = Some(id.clone());
                        json!({"event":"turn_started","turn_id":id})
                    }
                    (0..=1, Some(id)) => {
                        let id = id.clone();
                        if seq <= numbered {
                            tx.execute("INSERT INTO service_end VALUES(?,'n-a','w',?)", (&id, seq))?;
                        }
                        turn = None;
                        // A dismissal ends a turn beside any other event.
                        match dice.below(4) {
                            0 => json!({"event":"context_usage","used":1}),
                            1 => json!({"event":"turn_ended","turn_id":"other"}),
                            _ => json!({"event":"turn_ended","turn_id":id}),
                        }
                    }
                    (3..=5, _) => json!({"event":"permission_request","request_id":format!("q{}", dice.below(60))}),
                    (7, _) => json!({"event":"text","text":"permission_request"}),
                    _ => json!({"event":"text","text":"x".repeat(dice.below(1500) as usize)}),
                };
                let mut raw = json!({"frame":{"event":event}}).to_string();
                if dice.below(3) == 0 {
                    raw = raw.replace("permission_request", "\\u0070ermission_request");
                }
                tx.execute("INSERT INTO transcript_events VALUES('n-a','w',?,?)", (seq, raw))?;
                if seq <= numbered {
                    tx.execute("INSERT INTO transcript_numbers VALUES('n-a','w',?1,?1)", [seq])?;
                }
            }
            Ok(())
        })?;
        db.read_with(|tx| {
            let mut cursor = 1 + dice.below(count);
            let mut asked = Asked::new("w", cursor);
            loop {
                for _ in 0..12 {
                    let request = format!("q{}", dice.below(62));
                    let whole: bool = tx.query_row(WHOLE, (cursor, &request), |r| r.get(0))?;
                    let answer = loop {
                        let before = (asked.from, asked.through);
                        let step = asked.step(tx, "n-a", cursor, std::slice::from_ref(&request))?;
                        let read = before.0 - asked.from + asked.through - before.1;
                        assert!(read <= 2 * PAGE as u64, "{read}");
                        if let Some(answer) = step {
                            break answer;
                        }
                    };
                    assert_eq!(answer, whole, "{seed} {request} at {cursor}");
                    seen[usize::from(whole)] += 1;
                }
                if cursor == count {
                    return Ok(());
                }
                cursor = (cursor + 1 + dice.below(2500)).min(count);
            }
        })?;
    }
    assert!(seen.iter().all(|n| *n > 50), "{seen:?}");
    Ok(())
}

/// Counts SQLite's own steps, so a busy host changes nothing.
#[test]
fn one_page_costs_the_same_in_any_history() -> Result<()> {
    use std::sync::{
        Arc,
        atomic::{AtomicU64, Ordering::Relaxed},
    };
    let mut costs = vec![];
    for events in [20_000_u64, 200_000] {
        let mut db = rusqlite::Connection::open_in_memory()?;
        let steps = Arc::new(AtomicU64::new(0));
        let count = steps.clone();
        db.progress_handler(
            100,
            Some(move || {
                count.fetch_add(100, Relaxed);
                false
            }),
        )?;
        let tx = db.transaction()?;
        transcript::install(&tx)?;
        tx.execute_batch(&format!(
            "CREATE TABLE service_begin(attempt TEXT PRIMARY KEY,session TEXT,worker TEXT,position INTEGER);
             CREATE INDEX service_prompt_range ON service_begin(session,worker,position);
             CREATE TABLE service_end(attempt TEXT PRIMARY KEY,session TEXT,worker TEXT,position INTEGER);
             INSERT INTO transcript_heads VALUES('n-a','w',{events},{events},{events},0);
             WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<{events})
             INSERT INTO transcript_events SELECT 'n-a','w',i,CASE
               WHEN i%1000=1 THEN '{{\"frame\":{{\"event\":{{\"event\":\"turn_started\"}}}}}}'
               WHEN i%1000=0 THEN '{{\"frame\":{{\"event\":{{\"event\":\"turn_ended\",\"turn_id\":\"t'||(i/1000-1)||'\"}}}}}}'
               WHEN i%1000=2 THEN '{{\"frame\":{{\"event\":{{\"event\":\"permission_request\",\"request_id\":\"q'||(i/1000)||'\"}}}}}}'
               ELSE '{{\"frame\":{{\"event\":{{\"event\":\"text\"}}}}}}' END FROM n;
             INSERT INTO transcript_numbers SELECT session,epoch,seq,seq FROM transcript_events;
             INSERT INTO service_begin SELECT 't'||(seq/1000),'n-a','w',seq FROM transcript_events WHERE seq%1000=1;
             INSERT INTO service_end SELECT 't'||(seq/1000-1),'n-a','w',seq FROM transcript_events WHERE seq%1000=0;"
        ))?;
        steps.store(0, Relaxed);
        let missing: bool = tx.query_row(WHOLE, (events, "never"), |r| r.get(0))?;
        assert!(!missing);
        let whole = steps.swap(0, Relaxed);
        // The newest turn asked too: it is found at once.
        let mut asked = Asked::new("w", events - 1);
        let (mut reads, mut most) = (0, 0);
        for (request, ended) in [("q0", true), ("never", false)] {
            loop {
                let step = asked.step(&tx, "n-a", events - 1, &[request.into()])?;
                most = most.max(steps.swap(0, Relaxed));
                reads += 1;
                if let Some(answer) = step {
                    assert_eq!(answer, ended, "{request}");
                    break;
                }
            }
        }
        assert!(reads <= events / PAGE as u64 + 4, "{reads}");
        // Everything is known. One more event reads one event.
        assert_eq!(
            asked.step(&tx, "n-a", events, &["q0".into(), "never".into()])?,
            Some(false)
        );
        let next = steps.swap(0, Relaxed);
        println!("{events} events: whole {whole} steps, page {most}, next event {next}");
        assert!(next * 100 < whole, "{most} {next} {whole}");
        costs.push((most, next));
    }
    let (short, long) = (costs[0], costs[1]);
    assert!(
        long.0 <= short.0 + short.0 / 4 && long.1 <= short.1 + 400,
        "{costs:?}"
    );
    Ok(())
}
