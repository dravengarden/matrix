//! The Hub, SQLite and the actor are real. The worker and its ACP output are fakes.
use super::*;
use crate::{
    agent_model::Event as Output,
    store::{
        session_export::{PROVIDERS, rehearsal::Candidate},
        session_marks::LeftOut,
        transcript_source::{ANTHROPIC, MOVABLE, staying},
        transcripts::{Find, Row},
    },
    transcript::import::{Gate, Handover, Moving, Pace, Returning},
};

#[cfg(unix)]
mod crashes;

const NATIVE: &str = "0fede9a9-9877-439b-b73c-24b8b7151ca1";

fn gate(desk: &Desk) -> Gate {
    let floor = desk.directory().join("floor.json");
    let reader = crate::ledger_format::SESSIONS;
    std::fs::write(&floor, format!(r#"{{"schema":1,"readerSchema":{reader}}}"#)).unwrap();
    Gate::new(floor)
}

async fn rows(desk: &Desk) -> Vec<Row> {
    let mut transcript = desk.store.transcript(S).await.unwrap();
    transcript.find(&Find::default()).await.unwrap()
}

async fn prepare(dir: tempfile::TempDir, candidate: Candidate) -> Desk {
    let desk = Desk::for_provider(dir, candidate.name()).await;
    desk.store
        .locate_transcripts(desk.directory().join("home"))
        .await
        .unwrap();
    desk.hub.set_agent_session_id(S, NATIVE.to_owned());
    assert_eq!(desk.hub.agent_session_id_for_resume(S), None);
    for kind in [
        "user_message_chunk",
        "agent_thought_chunk",
        "agent_message_chunk",
    ] {
        let update = json!({
            "sessionUpdate": kind,
            "content": {"type": "text", "text": candidate.name()},
        });
        desk.hub.push(S, Output::Update { update });
    }
    if matches!(candidate, Candidate::DeepSeekHarness) {
        let update = json!({
            "sessionUpdate": "plan",
            "entries": [{"content": "one", "status": "completed", "priority": "medium"}],
        });
        desk.hub.push(S, Output::Update { update });
    }
    desk.hub.push(
        S,
        Output::TurnEnd {
            stop_reason: "end_turn".into(),
            usage: None,
        },
    );
    desk.flushed().await;
    let providers = desk.store.transcript_providers(S).await.unwrap();
    assert_eq!(providers, [candidate.name()]);
    let release = gate(&desk);
    assert_eq!(
        release.admits(&providers),
        candidate.name() == "antigravity"
    );
    let proposed = candidate.transcript(release);
    let before = rows(&desk).await;
    assert!(
        before
            .iter()
            .any(|row| row.payload["update"]["sessionUpdate"] == "agent_thought_chunk")
    );
    if matches!(candidate, Candidate::DeepSeekHarness) {
        assert!(
            before
                .iter()
                .any(|row| row.payload["update"]["sessionUpdate"] == "plan")
        );
    }
    let mut moving = Moving::begin(&proposed, &desk.store, desk.host.ledger(), S)
        .await
        .unwrap()
        .unwrap();
    assert!(moving.catch_up(None).await.unwrap());
    moving.seal(Handover::default(), 9).await.unwrap();
    assert!(desk.store.transcript_moved(S).await.unwrap());
    assert_eq!(rows(&desk).await, before);
    let mut seed = full();
    seed.settings.push((
        keys::SESSION_AUTOMATIC_RESTART_PREFIX,
        json!({"cmid": "head", "started": false, "held": true}),
    ));
    desk.seed(seed).await;
    desk
}

async fn take(desk: &Desk, candidate: Candidate) {
    let resume = desk.hub.agent_session_id_for_resume(S);
    assert_eq!(resume.as_deref(), Some(NATIVE));
    candidate
        .rehearse(S, resume, desk.moves().to_actor(S))
        .await
        .unwrap();
}

async fn round_trip(candidate: Candidate) {
    let mut desk = prepare(tempfile::tempdir().unwrap(), candidate).await;
    let before = desk.main().await;
    assert_eq!(before.columns["agent_session_id"], NATIVE);
    let events = rows(&desk).await;
    assert_eq!(before.settings["transcript_ledger:session:"], "moved");
    let denied = || session_import::refusals(&before);
    assert_eq!(denied(), [Refusal::Provider]);
    for resume in [None, Some("other".into())] {
        let error = candidate
            .rehearse(S, resume, desk.moves().to_actor(S))
            .await
            .unwrap_err();
        assert_eq!(reasons(&error), ["provider"]);
        assert_eq!(desk.owned(), None);
    }
    take(&desk, candidate).await;
    assert_eq!(desk.owned(), Some(1));
    let state = desk.state();
    assert!(state.paused);
    assert_eq!((state.queue.len(), state.drafts.len()), (3, 5));
    assert!(!state.identity.counts_restarts);
    let restart = state.restart.as_ref().unwrap();
    assert!(restart.held && !restart.started);
    assert_eq!(restart.cmid, "head");
    assert_eq!(desk.main().await, before);
    assert_eq!(denied(), [Refusal::Provider]);
    desk.moves().to_hub(S).await.unwrap();
    assert_eq!(desk.owned(), None);
    assert_eq!(desk.main().await, before);
    assert_eq!(
        desk.hub.agent_session_id_for_resume(S).as_deref(),
        Some(NATIVE)
    );
    let mut returning = Returning::begin(&Pace::default(), &desk.store, desk.host.ledger(), S)
        .await
        .unwrap()
        .unwrap();
    assert!(returning.catch_up(None).await.unwrap());
    returning.settle().await.unwrap();
    assert!(!desk.store.transcript_moved(S).await.unwrap());
    assert_eq!(rows(&desk).await, events);
    desk.nothing_left();
    desk.end().await;
}

#[tokio::test]
async fn protected_history_stays_even_in_a_rehearsal() {
    assert_eq!(MOVABLE, ["codex", "antigravity"]);
    assert_eq!(PROVIDERS, ["codex"]);
    assert_eq!(
        ANTHROPIC,
        ["claude-code", "claude-deepseek", "matrix-pi-anthropic"]
    );
    let candidate = Candidate::Antigravity;
    let desk = prepare(tempfile::tempdir().unwrap(), candidate).await;
    let mut stored = desk.main().await;
    for protected in ANTHROPIC {
        stored.providers = vec![candidate.name().into(), (*protected).into()];
        assert_eq!(
            staying(&stored.providers, &[candidate.name(), *protected]),
            Some(*protected)
        );
        assert!(!candidate.transcript(gate(&desk)).admits(&stored.providers));
        let check = async { session_import::refusals(&stored) };
        assert_eq!(
            candidate.rehearse(S, Some(NATIVE.into()), check).await,
            [Refusal::Provider]
        );
    }
    desk.end().await;
}

#[tokio::test]
async fn antigravity() {
    round_trip(Candidate::Antigravity).await;
}

#[tokio::test]
async fn matrix_pi_openai() {
    round_trip(Candidate::PiOpenAi).await;
}

#[tokio::test]
async fn matrix_pi_gemini() {
    round_trip(Candidate::PiGemini).await;
}

#[tokio::test]
async fn matrix_pi_deepseek() {
    round_trip(Candidate::PiDeepSeek).await;
}

#[tokio::test]
async fn deepseek_harness() {
    round_trip(Candidate::DeepSeekHarness).await;
}
