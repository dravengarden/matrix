//! A test-only package with a real stdio worker and an in-memory remote.
use super::*;
use std::collections::BTreeMap;

struct Observe {
    ready: blocking::Sender<()>,
    events: blocking::Sender<Event>,
    native: blocking::Sender<String>,
}

impl AgentSink for Observe {
    fn set_status(&self, _: &str, status: Status, _: Option<String>) {
        if status == Status::Running {
            let _ = self.ready.send(());
        }
    }
    fn push(&self, _: &str, event: Event) {
        let _ = self.events.send(event);
    }
    fn push_tagged(&self, sid: &str, event: Event, _: Option<String>) {
        self.push(sid, event);
    }
    fn set_config_options(&self, _: &str, _: Value) {}
    fn set_agent_session_id(&self, _: &str, id: String) {
        let _ = self.native.send(id);
    }
    fn set_session_usage(&self, _: &str, _: SessionUsage) {}
    fn schedule_wakeup(&self, _: &str, _: i64, _: String) {
        panic!("cloud output armed a timer");
    }
    fn session_is_system(&self, _: &str) -> bool {
        false
    }
    fn broadcast_error(&self, _: Option<String>, message: String) {
        panic!("worker error: {message}");
    }
    fn requeue_prompt(&self, _: &str, _: String, _: Vec<Value>, _: Option<String>) {
        panic!("automatic prompt replay");
    }
}

#[test]
fn a_replayed_cloud_tool_arms_no_wakeup() {
    use cowboy_provider_sdk::{RuntimeValue, StandardProviderSource, build_package};
    let source: StandardProviderSource = serde_json::from_str(include_str!(
        "../../../plugins/deepseek-harness/provider.json"
    ))
    .unwrap();
    let mut package = build_package(source.compile().unwrap()).unwrap();
    package.manifest.id = "test-cloud".into();
    let runtime = &mut package.manifest.runtime;
    runtime.environment = BTreeMap::from([(
        "MATRIX_ACP_V2".into(),
        RuntimeValue::Literal("required".into()),
    )]);
    let mut spec = fixture_spec(&package.manifest.id, "", false);
    spec.acp_v2_required = crate::provider::requires_v2(&package.manifest, None).unwrap();
    spec.env.clear();
    spec.command = "node".into();
    spec.args = vec![
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/components/provider-runtime/packages/skymote-acp/worker-fixture.mjs"
        )
        .into(),
    ];
    let work = tempfile::tempdir().unwrap();
    let mut previous = None;
    let timeout = Duration::from_secs(20);
    for expected in ["completed offline", "resumed"] {
        let (tx, rx) = mpsc::unbounded_channel();
        let (ready, started) = blocking::channel();
        let (events, updates) = blocking::channel();
        let (native, id) = blocking::channel();
        let sink: Arc<dyn AgentSink> = Arc::new(Observe {
            ready,
            events,
            native,
        });
        let path = work.path().to_owned();
        let launch = spec.clone();
        let start = previous
            .take()
            .map_or(NativeStart::New, NativeStart::Resume);
        let worker = std::thread::spawn(move || {
            crate::acp::run_agent_with_sink(&launch, "sess-cloud", path, start, false, rx, &sink)
        });
        started.recv_timeout(timeout).unwrap();
        tx.send(AgentCommand::TurnPrompt {
            turn_id: expected.into(),
            command_id: expected.into(),
            acknowledged_uncertain_sequence: None,
            blocks: vec![v1::ContentBlock::Text(v1::TextContent::new("fixture"))],
            cmid: Some(expected.into()),
        })
        .unwrap();
        let mut seen = Vec::new();
        loop {
            match updates.recv_timeout(timeout).unwrap() {
                Event::Update { update } => seen.push(update),
                Event::TurnEnd { .. } => break,
                _ => {}
            }
        }
        assert!(
            seen.iter().any(|u| u["content"]["text"] == expected),
            "{seen:?}"
        );
        if expected == "completed offline" {
            assert!(seen.iter().any(|u| u["toolCallId"] == "wake"), "{seen:?}");
            previous = Some(id.recv_timeout(timeout).unwrap());
            // Restart beyond the five-second best-effort cache window.
            let deadline = std::time::Instant::now() + timeout;
            while !std::fs::read_dir(work.path()).unwrap().any(|entry| {
                entry
                    .unwrap()
                    .path()
                    .extension()
                    .is_some_and(|ext| ext == "json")
            }) {
                assert!(std::time::Instant::now() < deadline, "missing replay cache");
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        drop(tx);
        assert!(worker.join().unwrap());
    }
}
