//! Every session of a Store to its actor and back, and a report without
//! anything that belongs to one session. `tools/rehearse-session-move.sh` runs
//! it on a private copy of a real Store; without one it uses made-up data.
use std::{collections::BTreeMap, path::Path, time::Instant};

use super::{tests::*, *};
use crate::{
    actor_ledger::{CoreTx, WriteClass},
    model::settings_keys as keys,
    remote_runtime::RemoteRuntime,
    session_import::StoredSession,
    transcript::sqlite::TranscriptTables,
};

/// A directory with the copy, `main.sqlite`.
const COPY: &str = "MATRIX_REHEARSAL_DIR";

#[derive(Debug, Default, serde::Serialize)]
struct Report {
    sessions: usize,
    /// Why sessions stay, as they are stored. One can have several reasons.
    stay: BTreeMap<&'static str, usize>,
    /// The same if the transcripts had moved.
    stay_with_transcript: BTreeMap<&'static str, usize>,
    /// What only a move that was tried has found.
    stay_when_tried: BTreeMap<&'static str, usize>,
    moved_and_returned: usize,
    queued: usize,
    drafts: usize,
    timers: usize,
    message_ids: usize,
    /// Kinds of rows that differ after the return. It has to be empty.
    differ: BTreeMap<&'static str, usize>,
    /// Failures without a reason. It has to be empty as well.
    failed: BTreeMap<&'static str, usize>,
    prompts_sent: usize,
    longest_move_ms: u128,
    longest_return_ms: u128,
    whole_ms: u128,
}

fn count(into: &mut BTreeMap<&'static str, usize>, name: &'static str) {
    *into.entry(name).or_default() += 1;
}

/// The kinds of rows that are not the same. Records that the Hub had only in
/// memory may be there in addition.
fn differ(before: &StoredSession, after: &StoredSession) -> Vec<&'static str> {
    let kept = |all: &StoredSession| {
        let mut known = all.dispatches.iter();
        known.all(|one| after.dispatches.contains(one))
    };
    let checks = [
        (before.columns == after.columns, "columns"),
        (before.settings == after.settings, "settings"),
        (before.transfers == after.transfers, "transfers"),
        (before.providers == after.providers, "providers"),
        (before.open == after.open, "open_rows"),
        (kept(before), "dispatches"),
    ];
    let different = checks.into_iter().filter(|(same, _)| !same);
    different.map(|(_, name)| name).collect()
}

/// The message IDs of a transcript that is still in the main Store.
async fn echoes(desk: &Desk, session: &str) {
    let ids = desk.store.message_ids_for_test(session).await.unwrap();
    let session = session.to_owned();
    let stored = (desk.host.ledger()).core(
        WriteClass::Command,
        move |tx: &CoreTx<'_, TranscriptTables>| {
            tx.execute(
                "INSERT INTO core_transcript_sessions(session_id,next_seq,projection)
             VALUES(?,?,'{}')",
                (&session, i64::try_from(ids.len())?),
            )?;
            for (seq, (cmid, at_ms)) in ids.iter().enumerate() {
                tx.execute(
                    "INSERT INTO core_transcript_rows(session_id,seq,event_kind,cmid,payload,
                     created_at_ms,updated_at_ms) VALUES(?1,?2,'update',?3,'{}',?4,?4)",
                    (&session, i64::try_from(seq)?, cmid, at_ms),
                )?;
            }
            Ok(())
        },
    );
    stored.await.unwrap();
}

async fn one(desk: &Desk, session: &str, report: &mut Report) -> Result<(), &'static str> {
    let stored = desk.main_of(session).await;
    let reasons = session_import::refusals(&stored);
    for reason in &reasons {
        count(&mut report.stay, reason.name());
    }
    // The transcripts move before the sessions do.
    let others: Vec<_> = (reasons.iter())
        .filter(|reason| **reason != Refusal::Transcript)
        .collect();
    for reason in &others {
        count(&mut report.stay_with_transcript, reason.name());
    }
    if !others.is_empty() {
        return Ok(());
    }
    let resident = desk.hub.ensure_resident(session, "rehearsal").await;
    if !resident.map_err(|_| "load")? {
        return Err("not_resident");
    }
    if !stored.settings.contains_key("transcript_ledger:session:") {
        echoes(desk, session).await;
    }
    (desk.setting_of(
        session,
        "transcript_ledger:session:",
        &serde_json::json!("moved"),
    ))
    .await;
    desk.hub.keep_output_in_ledger(session);
    desk.hub.learn_durable_output(session, []);
    let info = desk.hub.session_info(session).ok_or("no_session")?;
    if !desk.router.connected(&info.meta.machine_id) {
        let runtime = RemoteRuntime::for_test(desk.hub.clone(), Vec::new());
        desk.router.install(info.meta.machine_id.clone(), runtime);
    }

    let before = desk.main_of(session).await;
    let clock = Instant::now();
    if let Err(error) = desk.moves().to_actor(session).await {
        let stays = error.downcast_ref::<Stays>().ok_or("move")?;
        for reason in &stays.0 {
            count(&mut report.stay_when_tried, reason.name());
        }
        return Ok(());
    }
    report.longest_move_ms = report.longest_move_ms.max(clock.elapsed().as_millis());
    let state = desk.state_of(session);
    report.queued += state.queue.len();
    report.drafts += state.drafts.len();
    report.timers += (state.drafts.iter())
        .filter(|draft| draft.schedule.is_some())
        .count();
    let ids = "SELECT count(DISTINCT id) FROM (
        SELECT cmid AS id FROM core_session_prompts WHERE session_id=?1
        UNION SELECT id FROM core_session_commands WHERE session_id=?1)";
    let ids: usize = (desk.host.ledger())
        .read(|db| Ok(db.query_row(ids, [session], |row| row.get(0))?))
        .map_err(|_| "count")?;
    report.message_ids += ids;

    let clock = Instant::now();
    desk.moves().to_hub(session).await.map_err(|_| "return")?;
    report.longest_return_ms = report.longest_return_ms.max(clock.elapsed().as_millis());
    for part in differ(&before, &desk.main_of(session).await) {
        count(&mut report.differ, part);
    }
    report.moved_and_returned += 1;
    Ok(())
}

async fn rehearse(desk: &mut Desk) -> Report {
    let mut report = Report::default();
    let clock = Instant::now();
    for session in desk.store.session_ids().await.unwrap() {
        report.sessions += 1;
        if let Err(step) = one(desk, &session, &mut report).await {
            count(&mut report.failed, step);
        }
    }
    report.prompts_sent = desk.sent();
    report.whole_ms = clock.elapsed().as_millis();
    report
}

#[tokio::test]
async fn every_session_of_a_store_goes_out_and_in_again() {
    let copy = std::env::var_os(COPY);
    let mut desk = match &copy {
        Some(dir) => Desk::on_copy(Path::new(dir)).await,
        None => {
            let desk = Desk::new(full()).await;
            for (id, provider) in [("sess-2", "claude-code"), ("sess-3", "codex")] {
                desk.create(id, provider).await;
            }
            (desk.setting_of(
                "sess-3",
                keys::SESSION_FORK_PREFIX,
                &serde_json::json!({"state": "staging"}),
            ))
            .await;
            desk
        }
    };
    let report = rehearse(&mut desk).await;
    if copy.is_none() {
        assert_eq!((report.sessions, report.moved_and_returned), (3, 1));
        assert_eq!(report.stay["provider"], 1);
        assert_eq!(report.stay["fork_staging"], 1);
        assert_eq!((report.queued, report.drafts, report.timers), (3, 5, 2));
    }
    println!("{}", serde_json::to_string_pretty(&report).unwrap());
    let good = report.differ.is_empty() && report.failed.is_empty() && report.prompts_sent == 0;
    desk.end().await;
    assert!(good, "the report names what is wrong");
}
