use super::contract::{Answer, Authority, Candidate, Registry, Request};
use crate::actor_ledger::{HomeWriter, Ledger, RecoveryEvidence, Startup};
use anyhow::Result;
use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, Ordering};

const NAME: &str = "call-ranking";
const CONTRACT: &[u8] = include_bytes!(
    "../../../../actors/call-ranking/619e95ad17f0a088943fee78d3a55c322a267142be9f238d955218bf5ff40e36.json"
);
const CASES: &str = include_str!("../../../../actors/call-ranking/tests/replay.json");

fn registry() -> Result<Registry> {
    let mut registry = Registry::default();
    registry.register(NAME, "ranking:", CONTRACT, &["models", "reviewers"])?;
    Ok(registry)
}

fn uninstalled(root: &tempfile::TempDir) -> Result<Ledger> {
    let writer = HomeWriter::open(
        root.path(),
        10,
        1024,
        Startup::Live,
        RecoveryEvidence {
            deleted: &[],
            revoked: &[],
        },
    )?;
    Ok(Ledger::start(writer))
}

fn open(root: &tempfile::TempDir) -> Result<Ledger> {
    let ledger = uninstalled(root)?;
    Registry::install(&ledger)?;
    Ok(ledger)
}

struct Caller {
    scope: &'static str,
    active: AtomicBool,
    available: AtomicBool,
}
fn caller(scope: &'static str) -> Caller {
    Caller {
        scope,
        active: AtomicBool::new(true),
        available: AtomicBool::new(true),
    }
}
impl Authority for Caller {
    fn scope(&self) -> &str {
        self.scope
    }
    fn permits(&self, component: &str, operation: &str, key: Option<&str>) -> bool {
        self.active.load(Ordering::SeqCst)
            && component == NAME
            && (operation != "models" || self.scope == "first")
            && (key != Some("private-1") || self.available.load(Ordering::SeqCst))
    }
}

fn pool() -> Vec<Candidate> {
    (0..2)
        .map(|i| Candidate {
            key: format!("private-{i}"),
            facts: json!({"family":i, "variant":i, "effort":1, "sameFamily":false}),
        })
        .collect()
}

fn request(allowed: &[Candidate]) -> Request<'_> {
    Request {
        component: NAME,
        operation: "reviewers",
        id: "same",
        now_ms: 1,
        arguments: json!({"preferred":[],"fallback":[]}),
        allowed,
        current: Some(0),
    }
}

fn reply(input: &Value, state: Value) -> Value {
    json!({"actorId":input["snapshot"]["actorId"], "opId":input["op_id"],
        "expectedVersion":0, "state":state, "events":[], "effects":[],
        "objects":[], "wakes":[], "messages":[], "resources":[], "reservations":[]})
}

async fn absent(_: Value) -> Result<Option<Vec<u8>>> {
    Ok(None)
}
async fn unexpected(_: Value) -> Result<Option<Vec<u8>>> {
    panic!("unexpected execution")
}

#[test]
fn closed_registration_and_scoped_mcp() -> Result<()> {
    let mut registry = Registry::default();
    assert!(
        registry
            .register(NAME, "ranking:", CONTRACT, &["models"])
            .is_err()
    );
    let second = caller("second");
    assert!(registry.mcp(&second).is_none());
    for (before, after) in [
        ("reviewers", "models"),
        ("nullable", "float"),
        ("Position", "Choice"),
    ] {
        let bad = std::str::from_utf8(CONTRACT)?.replacen(before, after, 1);
        assert!(
            registry
                .register(NAME, "ranking:", bad.as_bytes(), &["models", "reviewers"])
                .is_err()
        );
    }
    registry.register(NAME, "ranking:", CONTRACT, &["models", "reviewers"])?;
    assert!(
        registry
            .register(NAME, "other:", CONTRACT, &["models", "reviewers"])
            .is_err()
    );
    assert_eq!(registry.discover(&caller("first")).len(), 2);
    assert_eq!(registry.discover(&second)[0].operation, "reviewers");
    let tool = registry.mcp(&second).unwrap().to_string();
    assert!(!tool.contains("models") && tool.contains("reviewers"));
    second.active.store(false, Ordering::SeqCst);
    assert!(registry.mcp(&second).is_none());
    Ok(())
}

#[tokio::test]
async fn same_examples_as_the_unsigned_worker() -> Result<()> {
    let registry = registry()?;
    let root = tempfile::tempdir()?;
    let ledger = open(&root)?;
    let scope = caller("first");
    let replay: Value = serde_json::from_str(CASES)?;
    for turn in replay["turns"].as_array().unwrap() {
        let mut args = turn["input"].clone();
        let fields = args.as_object_mut().unwrap();
        let tag = fields.remove("tag").unwrap();
        let allowed: Vec<_> = fields
            .remove("items")
            .unwrap()
            .as_array()
            .unwrap()
            .iter()
            .enumerate()
            .map(|(i, facts)| Candidate {
                key: format!("private-{i}"),
                facts: facts.clone(),
            })
            .collect();
        let req = Request {
            component: NAME,
            operation: tag.as_str().unwrap(),
            allowed: &allowed,
            id: turn["opId"].as_str().unwrap(),
            current: None,
            arguments: args,
            now_ms: turn["nowMs"].as_i64().unwrap(),
        };
        if turn["expect"] == "refuse" {
            assert!(
                registry
                    .route(&ledger, &scope, req, unexpected)
                    .await
                    .is_err()
            );
            continue;
        }
        let state = &turn["expect"]["state"];
        let value = registry
            .route(&ledger, &scope, req, |input| async move {
                let mut expected = turn["input"].clone();
                expected["nowMs"] = turn["nowMs"].clone();
                assert_eq!(input["input"], expected);
                assert!(!input.to_string().contains("private-"));
                Ok(Some(serde_json::to_vec(&reply(&input, state.clone()))?))
            })
            .await?;
        assert_eq!(
            value,
            Answer::Choice(state["choice"].as_u64().map(|i| format!("private-{i}")))
        );
    }
    Ok(())
}

#[tokio::test]
async fn forged_turns_and_changed_authority_commit_nothing() -> Result<()> {
    let root = tempfile::tempdir()?;
    let ledger = open(&root)?;
    let registry = registry()?;
    let scope = caller("first");
    let allowed = pool();
    for (field, changed) in [
        ("state", json!({"choice":2})),
        ("state", json!({"choice":0.25})),
        ("state", json!({"choice":0,"extra":true})),
        ("effects", json!([{}])),
        ("messages", json!([{}])),
        ("opId", json!("another")),
        ("actorId", json!("other")),
        ("expectedVersion", json!(1)),
        ("unknown", json!([])),
    ] {
        let result = registry
            .route(&ledger, &scope, request(&allowed), |input| async move {
                let mut forged = reply(&input, json!({"choice":1}));
                forged[field] = changed;
                Ok(Some(serde_json::to_vec(&forged)?))
            })
            .await;
        assert_eq!(result?, Answer::Choice(Some("private-0".into())), "{field}");
    }
    for bit in [&scope.available, &scope.active] {
        let result = registry
            .route(&ledger, &scope, request(&allowed), |input| async move {
                bit.store(false, Ordering::SeqCst);
                Ok(Some(serde_json::to_vec(&reply(
                    &input,
                    json!({"choice":1}),
                ))?))
            })
            .await;
        assert!(result.is_err());
        bit.store(true, Ordering::SeqCst);
    }
    assert_empty(&ledger)
}

fn assert_empty(ledger: &Ledger) -> Result<()> {
    let count: i64 = ledger.read(|db| {
        Ok(db.query_row(
            "SELECT count(*) FROM core_pack_operations_replies",
            [],
            |row| row.get(0),
        )?)
    })?;
    assert_eq!(count, 0);
    Ok(())
}

#[tokio::test]
async fn replay_is_scoped_bound_to_input_and_rechecked_after_restart() -> Result<()> {
    let root = tempfile::tempdir()?;
    let registry = registry()?;
    let first = caller("first");
    let second = caller("second");
    let mut allowed = pool();
    let selected = Answer::Choice(Some("private-1".into()));
    {
        let ledger = open(&root)?;
        let answer = registry
            .route(&ledger, &first, request(&allowed), |input| async move {
                Ok(Some(serde_json::to_vec(&reply(
                    &input,
                    json!({"choice":1}),
                ))?))
            })
            .await?;
        assert_eq!(answer, selected);
    }
    let ledger = open(&root)?;
    assert_eq!(
        registry
            .route(&ledger, &first, request(&allowed), unexpected)
            .await?,
        selected
    );
    assert_eq!(
        registry
            .route(&ledger, &second, request(&allowed), absent)
            .await?,
        Answer::Choice(Some("private-0".into()))
    );
    first.available.store(false, Ordering::SeqCst);
    assert!(
        registry
            .route(&ledger, &first, request(&allowed), unexpected)
            .await
            .is_err()
    );
    first.available.store(true, Ordering::SeqCst);
    allowed.reverse();
    assert!(
        registry
            .route(&ledger, &first, request(&allowed), unexpected)
            .await
            .is_err()
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn new_query_by_descriptor_only_and_no_fractional_answers() -> Result<()> {
    // A new tag with a different input and answer. No dispatch code for it.
    let mut descriptor: Value = serde_json::from_slice(CONTRACT)?;
    let types = &mut descriptor["types"];
    types["Command"]["variants"] = json!(["Query"]);
    types["Query"] = json!({"kind":"object","fields":[
        {"name":"tag","type":"Key","optional":false},
        {"name":"nowMs","type":"Time","optional":false},
        {"name":"number","type":"Code","optional":false}
    ]});
    types["Key"] = json!({"kind":"const","value":"count"});
    types["State"] =
        json!({"kind":"object","fields":[{"name":"total","type":"Code","optional":false}]});
    let mut registry = Registry::default();
    registry.register(
        NAME,
        "sample:",
        &serde_json::to_vec(&descriptor)?,
        &["count"],
    )?;
    let scope = caller("first");
    let root = tempfile::tempdir()?;
    let ledger = open(&root)?;
    let query = || Request {
        operation: "count",
        arguments: json!({"number":1}),
        current: None,
        ..request(&[])
    };
    for args in [
        json!({"number":1.25}),
        json!({"number":1,"items":[]}),
        json!({"number":1,"tag":"models"}),
    ] {
        assert!(
            registry
                .route(
                    &ledger,
                    &scope,
                    Request {
                        arguments: args,
                        ..query()
                    },
                    unexpected
                )
                .await
                .is_err()
        );
    }
    assert!(
        registry
            .route(&ledger, &scope, query(), absent)
            .await
            .is_err()
    );
    for failure in FAILURES {
        assert!(
            registry
                .route(&ledger, &scope, query(), |wire| failure.execute(wire))
                .await
                .is_err()
        );
    }
    assert_empty(&ledger)?;
    for total in [json!(0.25), json!(2)] {
        let result = registry
            .route(&ledger, &scope, query(), |input| async move {
                Ok(Some(serde_json::to_vec(&reply(
                    &input,
                    json!({"total":total}),
                ))?))
            })
            .await;
        if let Ok(answer) = result {
            assert_eq!(answer, Answer::Data(json!({"total":2})));
        }
    }
    assert_eq!(
        registry.route(&ledger, &scope, query(), unexpected).await?,
        Answer::Data(json!({"total":2}))
    );
    Ok(())
}

#[test]
fn duplicate_and_fractional_members_fail_before_projection() {
    for text in [
        r#"{"choice":1,"choice":0}"#,
        r#"{"nested":[{"a":1,"a":2}]}"#,
        r#"{"choice":1.5}"#,
    ] {
        assert!(serde_json::from_str::<super::reply::Reply>(text).is_err());
    }
}

#[tokio::test]
async fn simultaneous_answers_return_the_same_committed_winner() -> Result<()> {
    let registry = registry()?;
    let root = tempfile::tempdir()?;
    let ledger = open(&root)?;
    let scope = caller("first");
    let allowed = pool();
    let both = tokio::sync::Barrier::new(2);
    let barrier = &both;
    let run = |index: usize| {
        registry.route(&ledger, &scope, request(&allowed), move |wire| async move {
            barrier.wait().await;
            Ok(Some(serde_json::to_vec(&reply(
                &wire,
                json!({"choice":index}),
            ))?))
        })
    };
    let (a, b) = tokio::join!(run(0), run(1));
    let answer = a?;
    assert_eq!(answer, b?);
    assert_eq!(
        registry
            .route(&ledger, &scope, request(&allowed), unexpected)
            .await?,
        answer
    );
    Ok(())
}

#[derive(Clone, Copy, Debug)]
enum Failure {
    Timeout,
    Transport,
    Garbage,
    Forged,
    Missing,
}

const FAILURES: [Failure; 5] = [
    Failure::Timeout,
    Failure::Transport,
    Failure::Garbage,
    Failure::Forged,
    Failure::Missing,
];

impl Failure {
    async fn execute(self, wire: Value) -> Result<Option<Vec<u8>>> {
        match self {
            Self::Timeout => std::future::pending().await,
            Self::Transport => anyhow::bail!("offline"),
            Self::Garbage => Ok(Some(b"malformed".to_vec())),
            Self::Forged => {
                let mut forged = reply(&wire, json!({"choice":0}));
                forged["effects"] = json!([{}]);
                Ok(Some(serde_json::to_vec(&forged)?))
            }
            Self::Missing => Ok(None),
        }
    }
}

#[tokio::test(start_paused = true)]
async fn selection_failure_keeps_current_without_a_receipt() -> Result<()> {
    let root = tempfile::tempdir()?;
    let ledger = open(&root)?;
    let registry = registry()?;
    let scope = caller("first");
    let allowed = pool();
    for failure in FAILURES {
        for current in [Some(1), None] {
            let req = Request {
                current,
                ..request(&allowed)
            };
            let start = tokio::time::Instant::now();
            let answer = registry
                .route(&ledger, &scope, req, |wire| failure.execute(wire))
                .await?;
            assert_eq!(
                answer,
                Answer::Choice(current.map(|_| "private-1".into())),
                "{failure:?}"
            );
            assert!(start.elapsed() < std::time::Duration::from_secs(1));
            assert_empty(&ledger)?;
        }
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn selection_failure_cannot_restore_lost_rights() -> Result<()> {
    let root = tempfile::tempdir()?;
    let ledger = open(&root)?;
    let registry = registry()?;
    let scope = caller("first");
    let allowed = pool();
    for failure in FAILURES {
        for (bit, current) in [(&scope.active, None), (&scope.available, Some(1))] {
            let req = Request {
                current,
                ..request(&allowed)
            };
            let result = registry
                .route(&ledger, &scope, req, |wire| async move {
                    tokio::task::yield_now().await;
                    bit.store(false, Ordering::SeqCst);
                    failure.execute(wire).await
                })
                .await;
            assert_eq!(
                result.unwrap_err().to_string(),
                "operation denied",
                "{failure:?}"
            );
            bit.store(true, Ordering::SeqCst);
        }
    }
    assert_empty(&ledger)
}

#[tokio::test]
async fn selection_failure_does_not_hide_ledger_errors_or_conflicts() -> Result<()> {
    let root = tempfile::tempdir()?;
    let ledger = uninstalled(&root)?;
    let registry = registry()?;
    let scope = caller("first");
    let allowed = pool();
    assert!(
        registry
            .route(&ledger, &scope, request(&allowed), unexpected)
            .await
            .is_err()
    );
    Registry::install(&ledger)?;
    registry
        .route(&ledger, &scope, request(&allowed), |wire| async move {
            Ok(Some(serde_json::to_vec(&reply(
                &wire,
                json!({"choice":null}),
            ))?))
        })
        .await?;
    let changed = Request {
        now_ms: 2,
        ..request(&allowed)
    };
    let error = registry
        .route(&ledger, &scope, changed, unexpected)
        .await
        .unwrap_err();
    assert_eq!(error.to_string(), "operation conflict");
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn bounded_text_query_checks_unicode_and_unavailable_pack() -> Result<()> {
    let mut registry = Registry::default();
    let descriptor = include_bytes!(
        "../../../../actors/agent-api-views/b58806555db60fba072238b4c27bb280aab2c1adb78ed965afa53e26b0307682.json"
    );
    registry.register(
        NAME,
        "sample:",
        descriptor,
        &["plan", "events", "problem", "help"],
    )?;
    let root = tempfile::tempdir()?;
    let ledger = open(&root)?;
    let scope = caller("first");
    let query = |n| Request {
        operation: "problem",
        arguments: json!({"code":"🦀".repeat(n)}),
        current: None,
        ..request(&[])
    };
    let error = registry
        .route(&ledger, &scope, query(321), unexpected)
        .await
        .unwrap_err();
    assert_eq!(error.to_string(), "invalid command");
    let error = registry
        .route(&ledger, &scope, query(320), absent)
        .await
        .unwrap_err();
    assert_eq!(error.to_string(), "operation unavailable");
    let start = tokio::time::Instant::now();
    let error = registry
        .route(&ledger, &scope, query(320), |_| std::future::pending())
        .await
        .unwrap_err();
    assert!(error.is::<tokio::time::error::Elapsed>());
    assert_eq!(start.elapsed().as_secs(), 10);
    for len in [65537, 65536] {
        let result = registry
            .route(&ledger, &scope, query(320), |wire| async move {
                Ok(Some(serde_json::to_vec(&reply(
                    &wire,
                    json!({"text":"🦀".repeat(len)}),
                ))?))
            })
            .await;
        if len == 65537 {
            assert!(result.is_err());
        } else {
            assert_eq!(result?, Answer::Data(json!({"text":"🦀".repeat(len)})));
        }
    }
    Ok(())
}
