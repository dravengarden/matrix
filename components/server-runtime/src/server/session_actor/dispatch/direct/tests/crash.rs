//! Real process death around the fake ports and the two sender commits.
use std::{os::unix::process::ExitStatusExt as _, process};

use super::*;

fn kill(path: &Path, point: &str, reply: &str) -> Result<()> {
    let (_, module) = module_path!().split_once("::").unwrap();
    let parent = module.strip_suffix("::crash").unwrap();
    let status = process::Command::new(std::env::current_exe()?)
        .args(["--exact", "--ignored", &format!("{parent}::child")])
        .env("DIRECT_TEST_HOME", path)
        .env("DIRECT_TEST_REPLY", reply)
        .env(faults::KILL_AT, point)
        .status()?;
    assert_eq!(status.signal(), Some(9), "{point} {reply}");
    Ok(())
}

fn evidence(d: &Direct<Fake>, point: &str, expected: Option<&str>) -> Result<()> {
    let access = &d.ledger;
    access.read(|db| {
        let text = rows::item(db, access.cas(), "s", "item")?.unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&text)?,
            json!({"text":"hello","content":[]})
        );
        let record: (i64, Option<String>, Option<String>) = db.query_row(
            "SELECT count(*),min(command_id),min(outcome) FROM core_delivery_sends",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
        assert_eq!(record.0, i64::from(expected.is_some()), "{point}");
        assert_eq!(
            record.1,
            expected.map(|_| format!("handoff:{ID}")),
            "{point}"
        );
        assert_eq!(record.2.as_deref(), expected, "{point}");
        let execution: Option<String> = db.query_row(
            "SELECT min(execution) FROM effects WHERE effect_id=?",
            [ID],
            |row| row.get(0),
        )?;
        let recovered = match point {
            "before-intent" => None,
            "intent" => Some("Prepared"),
            "attempt" => Some("WorkerLost"),
            _ => Some("Abandoned"),
        };
        assert_eq!(execution.as_deref(), recovered, "{point}");
        if expected == Some("unknown") {
            assert!(!Sends::available(
                db,
                "s",
                "another",
                Some("fresh"),
                NEW_ID,
                true
            )?);
        }
        Ok(())
    })
}

async fn recover(point: &str, reply: &str, expected: Option<&str>, written: bool) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path();
    kill(path, point, reply)?;
    let d = handler(open(path)?, path, Mode::Normal).await;
    evidence(&d, point, expected)?;
    if point == "returned" {
        visible_prompt(&d).await?;
    }
    for _ in 0..2 {
        let answer = send(&d).await;
        match expected {
            Some("delivered") => assert_eq!(answer?.outcome, EffectOutcome::Applied),
            Some("refused") => {
                let answer = answer?;
                assert_eq!(answer.outcome, EffectOutcome::NotApplied);
                assert_eq!(answer.result[UNSTARTED], !written);
            }
            _ => assert!(answer.is_err(), "{point} {reply}"),
        }
    }
    evidence(&d, point, expected)?;
    assert_eq!(d.transport.admissions.load(Ordering::SeqCst), 0);
    assert_eq!(d.transport.starts.load(Ordering::SeqCst), 0);
    let frames = path.join("frames");
    if written {
        assert_eq!(fs::read_to_string(frames)?, format!("handoff:{ID}\n"));
    } else if point == "before-write" {
        assert_eq!(fs::metadata(frames)?.len(), 0);
    } else {
        assert!(!frames.exists(), "{point} {reply}");
    }
    Ok(())
}

pub(super) async fn matrix() -> Result<()> {
    for point in [
        "before-intent",
        "intent",
        "attempt",
        "claimed",
        "preparing",
        "prepared",
        "marking",
    ] {
        recover(point, "delivered", None, false).await?;
    }
    for point in [
        "marked",
        "before-gate",
        "checked",
        "admitting",
        "admitted",
        "before-write",
    ] {
        recover(point, "delivered", Some("unknown"), false).await?;
    }
    recover("written", "delivered", Some("unknown"), true).await?;
    recover("lost", "lost", Some("unknown"), true).await?;
    for reply in ["delivered", "refused", "expired"] {
        let written = reply != "expired";
        for point in ["reply", "received", "settling"] {
            recover(point, reply, Some("unknown"), written).await?;
        }
        let outcome = if written { reply } else { "refused" };
        recover("settled", reply, Some(outcome), written).await?;
    }
    for point in ["before-return", "returned"] {
        recover(point, "refused", Some("refused"), true).await?;
    }
    Ok(())
}
