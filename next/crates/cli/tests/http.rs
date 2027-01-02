#![allow(clippy::disallowed_methods)]
use axum::{Router, extract::Request, routing::post};
use clap::Parser;
use cli::Cli;
use futures_util::StreamExt;
use serde_json::{Value, json};
use service::{
    PATH,
    fake::{Fake, Fixture},
    generated::Response,
    http::{Caller, router},
};
use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tower::ServiceExt;

thread_local! {
    /// The servers of a test, by their port.
    static HOSTS: RefCell<BTreeMap<String, Router>> = RefCell::default();
    static MADE: Cell<u16> = const { Cell::new(0) };
}

struct Server {
    endpoint: String,
}

impl Drop for Server {
    fn drop(&mut self) {
        HOSTS.with_borrow_mut(|hosts| hosts.remove(&self.endpoint));
    }
}

async fn by_host(request: Request) -> axum::response::Response {
    let host = request.headers()["host"].to_str().unwrap();
    let app = HOSTS.with_borrow(|hosts| hosts[host].clone());
    app.oneshot(request).await.unwrap()
}

fn agent(session: &str) -> Caller {
    Caller::AgentSession {
        session: session.into(),
    }
}

impl Server {
    async fn signed(fake: Fake, caller: Caller) -> Self {
        Self::serve(router(fake).layer(axum::Extension(caller))).await
    }

    async fn serve(app: Router) -> Self {
        let number = MADE.get() + 1;
        MADE.set(number);
        if number == 1 {
            let world = net::sim::world().unwrap();
            tokio::spawn(axum::serve(world, Router::new().fallback(by_host)).into_future());
        }
        let endpoint = format!("127.0.0.1:{number}");
        HOSTS.with_borrow_mut(|hosts| hosts.insert(endpoint.clone(), app));
        Self { endpoint }
    }

    async fn fixture(fixture: Fixture) -> Self {
        Self::signed(Fake::new("fixture".into(), fixture), person()).await
    }

    fn cli(&self, args: &[&str]) -> Cli {
        Cli::try_parse_from(
            ["cli", "--endpoint", &self.endpoint]
                .into_iter()
                .chain(args.iter().copied()),
        )
        .unwrap()
    }

    async fn call(&self, args: &[&str]) -> Value {
        let reply = self.cli(args).execute().await.unwrap();
        serde_json::to_value(reply).unwrap()
    }

    async fn accept(&self, args: &[&str]) {
        let reply = self.call(args).await;
        assert_eq!(reply["tag"], "accepted", "{reply}");
        assert_eq!(reply["operation"], args[1]);
        assert_eq!(reply["session"], args[2]);
    }

    async fn refuse(&self, args: &[&str], field: &str) {
        let error = self.call(args).await;
        assert_eq!(error["tag"], "error", "{error}");
        assert_eq!(error["field"], field, "{error}");
        assert!(!error["rule"].as_str().unwrap().is_empty());
    }

    async fn page(&self, name: &str) -> Vec<Value> {
        self.call(&[name, "s"]).await["items"]
            .as_array()
            .unwrap()
            .clone()
    }
}

const CREATE: &[&str] = &["create", "c", "s", "fixture"];
const FIRST: &[&str] = &["prompt", "p", "s", "  one\n🫧  "];
const SECOND: &[&str] = &["prompt", "q", "s", "two"];
const APPROVE: &[&str] = &["approve", "a", "s", "p", "allow", "1", "1"];

#[tasks::test]
async fn every_accepted_prompt_has_one_state_and_full_text() {
    let s = Server::fixture(Fixture::Normal).await;
    s.accept(CREATE).await;
    assert_eq!(
        s.call(&["list"]).await["sessions"],
        json!([{"session":"s","provider":"fixture","title":"s","created_ms":0,"changed_ms":0,"last":0,"activity":"idle","approvals":0,"questions":0,"queued":0,"start":{"tag":"ready"}}])
    );
    s.accept(FIRST).await;
    s.accept(SECOND).await;
    s.refuse(
        &["approve", "early", "s", "q", "allow", "1", "2"],
        "request",
    )
    .await;
    s.refuse(&["approve", "bad", "s", "p", "other", "1", "1"], "option")
        .await;
    let items = s.page("history").await;
    assert_eq!(items.len(), 2);
    assert_eq!(
        items[0]["state"]["reason"],
        json!({"tag":"approval","request":"p","epoch":1,"sequence":1,"question":"Deliver this fixture prompt?","options":["allow","deny"]})
    );
    assert_eq!(items[1]["state"]["reason"]["tag"], "queued");
    s.accept(APPROVE).await;
    s.accept(&["stop", "b", "s", "q"]).await;
    s.refuse(&["approve", "late", "s", "q", "allow", "1", "2"], "request")
        .await;
    s.refuse(&["stop", "again", "s", "p"], "prompt").await;
    let history = s.page("history").await;
    assert_eq!(
        history,
        vec![
            json!({"prompt":"p","text":FIRST[3],"state":{"tag":"delivered","reply":"fixture reply"}}),
            json!({"prompt":"q","text":"two","state":{"tag":"kept","reason":"stopped"}})
        ]
    );
    assert_eq!(s.page("reasons").await, history[1..]);
}

#[tasks::test]
async fn concurrent_replay_does_not_duplicate_or_retarget() {
    let s = Server::fixture(Fixture::Normal).await;
    s.accept(CREATE).await;
    s.accept(CREATE).await;
    s.refuse(&["create", "different", "s", "fixture"], "session")
        .await;
    tokio::join!(s.accept(FIRST), s.accept(FIRST));
    s.refuse(&["prompt", "p", "s", "changed"], "operation")
        .await;
    s.accept(SECOND).await;
    s.accept(APPROVE).await;
    s.accept(APPROVE).await;
    s.refuse(&["approve", "a", "s", "q", "allow", "1", "2"], "operation")
        .await;
    s.refuse(
        &["approve", "again", "s", "p", "allow", "1", "1"],
        "request",
    )
    .await;
    s.accept(&["approve", "d", "s", "q", "deny", "1", "2"])
        .await;
    let rows = s.page("history").await;
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["text"], FIRST[3]);
    assert_eq!(rows[1]["state"], json!({"tag":"kept","reason":"denied"}));
}

#[tasks::test]
async fn uncertainty_is_visible_without_a_second_draft_or_send() {
    let s = Server::fixture(Fixture::LostStart).await;
    let unknown = json!({"tag":"unknown","attempt_id":"c","link":"/sessions/s"});
    assert_eq!(s.call(CREATE).await["start"], unknown);
    assert_eq!(s.call(CREATE).await["start"], unknown);
    s.refuse(FIRST, "session").await;
    assert_eq!(s.call(&["reasons", "s"]).await["summary"]["start"], unknown);

    let s = Server::fixture(Fixture::LostWrite).await;
    s.accept(CREATE).await;
    s.accept(FIRST).await;
    s.accept(APPROVE).await;
    s.accept(FIRST).await;
    s.accept(SECOND).await;
    s.refuse(&["stop", "st", "s", "p"], "prompt").await;
    s.refuse(
        &["approve", "retry", "s", "p", "allow", "1", "1"],
        "request",
    )
    .await;
    let unknown = json!({"tag":"unknown","attempt_id":"a","link":"/sessions/s"});
    let rows = s.page("reasons").await;
    assert_eq!(rows.len(), 2);
    assert_eq!(
        rows[0],
        json!({"prompt":"p","text":FIRST[3],"state":{"tag":"waiting","reason":unknown}})
    );
    assert_eq!(rows[1]["state"]["reason"]["tag"], "queued");
}

#[tasks::test]
async fn full_history_preserves_every_item_and_allows_stop_and_replay() {
    let s = Server::fixture(Fixture::Normal).await;
    s.accept(CREATE).await;
    for i in 0..32 {
        s.accept(&["prompt", &format!("p{i}"), "s", "text"]).await;
    }
    s.refuse(FIRST, "text").await;
    s.accept(&["prompt", "p0", "s", "text"]).await;
    s.accept(&["stop", "stop", "s", "p0"]).await;
    let rows = s.page("history").await;
    assert_eq!(rows.len(), 32);
    assert_eq!(rows[0]["state"]["tag"], "kept");
    assert_eq!(rows[1]["state"]["tag"], "held");
    s.accept(&["resume", "go", "s"]).await;
    assert_eq!(
        s.page("history").await[1]["state"]["reason"]["request"],
        "p1"
    );
}

#[tasks::test]
async fn raw_http_rejects_unknown_duplicate_and_oversized_data_before_acceptance() {
    let s = Server::fixture(Fixture::Normal).await;
    s.refuse(&["create", "x", "s", "disabled"], "provider")
        .await;
    s.accept(CREATE).await;
    let client = net::client(None).no_proxy().build().unwrap();
    let url = format!("http://{}{PATH}", s.endpoint);
    for body in [
        r#"{"tag":"future"}"#.into(),
        r#"{"tag":"prompt","session":"s","text":"x","operation":"p","extra":1}"#.into(),
        r#"{"tag":"prompt","session":"s","text":"x","operation":"p","operation":"q"}"#.into(),
        json!({"tag":"prompt","session":"s","text":"  ","operation":"p"}).to_string(),
        json!({"tag":"prompt","session":"s","text":"x","operation":"?"}).to_string(),
        json!({"tag":"prompt","session":"s","text":"x".repeat(8193),"operation":"p"}).to_string(),
        " ".repeat(65537),
    ] {
        let reply = client
            .post(&url)
            .header("content-type", "application/json")
            .body(body)
            .send()
            .await
            .unwrap();
        assert!(reply.status().is_client_error());
        let Response::Problem(error) =
            serde_json::from_slice(&reply.bytes().await.unwrap()).unwrap()
        else {
            panic!("expected problem")
        };
        assert!(!error.field.is_empty() && !error.rule.is_empty());
    }
    assert!(s.page("history").await.is_empty());
    s.accept(FIRST).await;
}

#[tasks::test]
async fn a_bad_receipt_or_redirect_is_unknown_and_never_retried() {
    for (code, body) in [
        (
            200,
            r#"{"tag":"accepted","operation":"other","session":"s"}"#,
        ),
        (
            200,
            r#"{"tag":"accepted","operation":"p","session":"s","future":true}"#,
        ),
        (200, "{"),
        (307, ""),
    ] {
        let count = Arc::new(AtomicUsize::new(0));
        let seen = count.clone();
        let route = post(move || async move {
            seen.fetch_add(1, Ordering::Relaxed);
            (
                axum::http::StatusCode::from_u16(code).unwrap(),
                [("location", PATH)],
                body,
            )
        });
        let s = Server::serve(Router::new().route(PATH, route)).await;
        let error = s.cli(FIRST).execute().await.unwrap_err();
        assert!(error.contains("outcome unknown for p"));
        assert_eq!(count.load(Ordering::Relaxed), 1);
    }
}

/// A service that takes a prompt and says nothing, or stops in its answer.
#[tasks::test]
async fn nothing_is_sent_again_after_the_ten_seconds_of_an_answer() {
    for answers in [false, true] {
        let count = Arc::new(AtomicUsize::new(0));
        let seen = count.clone();
        let route = post(move || async move {
            seen.fetch_add(1, Ordering::Relaxed);
            if !answers {
                std::future::pending::<()>().await;
            }
            let begins = futures_util::stream::once(async { Ok::<_, std::io::Error>("{") });
            axum::body::Body::from_stream(begins.chain(futures_util::stream::pending()))
        });
        let s = Server::serve(Router::new().route(PATH, route)).await;
        let mut asked = std::pin::pin!(s.cli(FIRST).execute());
        let early = clock::timeout(Duration::from_millis(9_999), &mut asked).await;
        assert!(early.is_err());
        let ended = clock::timeout(Duration::from_millis(2), asked).await;
        let error = ended.unwrap().unwrap_err();
        assert!(error.contains("outcome unknown for p"), "{error}");
        clock::sleep(Duration::from_secs(60)).await;
        assert_eq!(count.load(Ordering::Relaxed), 1);
    }
}

#[tasks::test]
async fn create_preserves_first_text_and_only_its_exact_approval_can_settle_it() {
    let create = &["create", "c", "s", "fixture", "begin here"];
    let s = Server::fixture(Fixture::Normal).await;
    s.accept(create).await;
    s.accept(create).await;
    for (epoch, sequence) in [("2", "1"), ("1", "2")] {
        s.refuse(
            &["approve", "stale", "s", "c", "allow", epoch, sequence],
            "request",
        )
        .await;
    }
    s.accept(&["approve", "a", "s", "c", "allow", "1", "1"])
        .await;
    let items = s.page("history").await;
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["text"], "begin here");
    assert_eq!(items[0]["state"]["tag"], "delivered");
    let lost = Server::fixture(Fixture::LostStart).await;
    lost.accept(create).await;
    let pending = lost.page("reasons").await;
    assert_eq!(pending[0]["text"], "begin here");
    assert_eq!(pending[0]["state"]["reason"]["tag"], "unknown");
}

#[tasks::test]
async fn equal_text_with_a_fresh_id_stays_queued_behind_an_unknown_attempt() {
    let s = Server::fixture(Fixture::LostWrite).await;
    s.accept(CREATE).await;
    s.accept(FIRST).await;
    s.accept(APPROVE).await;
    s.accept(&["prompt", "copy", "s", FIRST[3]]).await;
    assert_eq!(
        s.page("history").await[1]["state"]["reason"]["tag"],
        "queued"
    );
}

#[tasks::test]
async fn lookup_is_bound_to_the_original_start_and_cannot_create() {
    let s = Server::fixture(Fixture::LostStartFound).await;
    s.refuse(&["lookup", "s", "c"], "session").await;
    s.accept(CREATE).await;
    assert_eq!(s.call(CREATE).await["start"]["tag"], "unknown");
    s.refuse(&["lookup", "s", "different"], "operation").await;
    s.refuse(FIRST, "session").await;
    let result = s.call(&["lookup", "s", "c"]).await;
    assert_eq!(result["record"]["summary"]["start"]["tag"], "ready");
    assert_eq!(s.call(&["lookup", "s", "c"]).await, result);
    s.accept(FIRST).await;
    assert_eq!(
        s.call(&["list"]).await["sessions"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    let lost = Server::fixture(Fixture::LostStart).await;
    lost.accept(CREATE).await;
    assert_eq!(
        lost.call(&["lookup", "s", "c"]).await["record"]["summary"]["start"]["tag"],
        "unknown"
    );
    lost.refuse(FIRST, "session").await;
}

#[tasks::test]
async fn native_reads_survive_pack_failure_without_losing_an_accepted_item() {
    use service::fake::PackFailure;
    let fake = Fake::new("fixture".into(), Fixture::Normal);
    let s = Server::signed(fake.clone(), person()).await;
    s.accept(CREATE).await;
    s.accept(FIRST).await;
    s.accept(APPROVE).await;
    s.accept(SECOND).await;
    s.accept(&["stop", "st", "s", "q"]).await;
    s.accept(&["prompt", "pending", "s", "later"]).await;
    s.accept(&["resume", "continue", "s"]).await;
    for failure in [
        PackFailure::Failed,
        PackFailure::Timeout,
        PackFailure::Limit,
        PackFailure::Unreadable,
    ] {
        fake.set_pack_failure("fixture", Some(failure));
        s.accept(FIRST).await;
        s.refuse(&["prompt", "new", "s", "refuse"], "operation")
            .await;
        let rows = s.page("history").await;
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0]["state"]["tag"], "delivered");
        assert_eq!(rows[0]["text"], FIRST[3]);
        assert_eq!(rows[1]["state"]["tag"], "kept");
        assert_eq!(rows[1]["text"], "two");
        assert_eq!(rows[2]["state"]["reason"]["tag"], "unavailable");
        assert_eq!(rows[2]["text"], "later");
        assert_eq!(s.page("reasons").await, rows[1..]);
    }
    fake.set_pack_failure("fixture", None);
    assert_eq!(
        s.page("history").await[2]["state"]["reason"]["tag"],
        "approval"
    );
}

#[tasks::test]
async fn lookup_only_settles_the_matching_write() {
    let s = Server::fixture(Fixture::LostWriteFound).await;
    s.accept(CREATE).await;
    s.accept(FIRST).await;
    s.accept(APPROVE).await;
    s.accept(SECOND).await;
    s.accept(&["create", "other", "t", "fixture"]).await;
    s.refuse(&["lookup", "t", "a"], "operation").await;
    s.refuse(&["lookup", "s", "p"], "operation").await;
    let before = s.page("history").await;
    assert_eq!(before[0]["state"]["reason"]["attempt_id"], "a");
    assert_eq!(before[1]["state"]["reason"]["tag"], "queued");
    let result = s.call(&["lookup", "s", "a"]).await;
    assert_eq!(result["record"]["items"][0]["state"]["tag"], "delivered");
    assert_eq!(
        result["record"]["items"][1]["state"]["reason"]["tag"],
        "approval"
    );
    assert_eq!(result, s.call(&["lookup", "s", "a"]).await);
    s.accept(APPROVE).await;
    assert_eq!(s.page("history").await.len(), 2);
}

#[tasks::test]
async fn text_boundary_refuses_before_acceptance_and_keeps_stop_available() {
    let s = Server::fixture(Fixture::Normal).await;
    s.accept(CREATE).await;
    let text = "🦀".repeat(8192);
    let error = s.call(&["prompt", "p", "s", &format!("{text}x")]).await;
    assert_eq!(error["field"], "text");
    assert!(error["rule"].as_str().unwrap().contains("8192"));
    assert!(s.page("history").await.is_empty());
    s.accept(&["prompt", "p", "s", &text]).await;
    s.accept(&["stop", "stop", "s", "p"]).await;
    assert_eq!(s.page("history").await[0]["text"], text);
}

#[tasks::test]
async fn replacement_waits_for_the_next_turn_including_queued_text() {
    let fake = Fake::new("fixture".into(), Fixture::Normal);
    let s = Server::signed(fake.clone(), person()).await;
    s.accept(CREATE).await;
    s.accept(FIRST).await;
    s.accept(SECOND).await;
    fake.install("fixture", Fixture::LostWrite);
    s.accept(APPROVE).await;
    s.accept(&["approve", "b", "s", "q", "allow", "1", "2"])
        .await;
    let rows = s.page("history").await;
    assert_eq!(rows[0]["state"]["tag"], "delivered");
    assert_eq!(rows[1]["state"]["reason"]["tag"], "unknown");
    fake.install("fixture", Fixture::LostWriteFound);
    s.call(&["lookup", "s", "b"]).await;
    assert_eq!(s.page("history").await, rows);
}

#[tasks::test]
async fn failure_and_removal_are_local_and_never_substitute_another_version() {
    use service::fake::PackFailure;
    let fake = Fake::new("fixture".into(), Fixture::Normal);
    let s = Server::signed(fake.clone(), person()).await;
    s.accept(CREATE).await;
    s.accept(FIRST).await;
    fake.install("other", Fixture::Normal);
    fake.set_pack_failure("fixture", Some(PackFailure::Failed));
    s.accept(&["create", "d", "t", "other", "hello"]).await;
    s.refuse(APPROVE, "operation").await;
    fake.remove("fixture");
    s.accept(&["approve", "ok", "t", "d", "allow", "1", "1"])
        .await;
    s.refuse(&["create", "e", "u", "fixture"], "provider").await;
    s.accept(FIRST).await;
    let rows = s.page("history").await;
    assert_eq!(rows[0]["text"], FIRST[3]);
    assert_eq!(rows[0]["state"]["reason"]["tag"], "unavailable");
    fake.install("fixture", Fixture::LostWrite);
    s.refuse(APPROVE, "operation").await;
    fake.install("fixture", Fixture::Normal);
    s.accept(APPROVE).await;
    assert_eq!(s.page("history").await[0]["state"]["tag"], "delivered");
}

#[tasks::test]
async fn unsigned_commands_cannot_claim_an_identity() {
    let s = Server::serve(router(Fake::new("fixture".into(), Fixture::Normal))).await;
    let client = net::client(None).no_proxy().build().unwrap();
    for body in [
        json!({"tag":"list"}),
        json!({"tag":"create","operation":"c","session":"s","provider":"fixture"}),
        json!({"tag":"create","operation":"c","session":"s","provider":"fixture","by":"person"}),
    ] {
        let response = client
            .post(format!("http://{}{PATH}", s.endpoint))
            .header("content-type", "application/json")
            .header("x-caller", "person")
            .header("x-agent-session", "s")
            .body(body.to_string())
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), reqwest::StatusCode::UNAUTHORIZED);
    }
}

#[tasks::test]
async fn trusted_caller_owns_reads_changes_and_exact_replays() {
    let fake = Fake::new("fixture".into(), Fixture::Normal);
    let owner = Server::signed(fake.clone(), agent("origin")).await;
    owner.accept(CREATE).await;
    owner.accept(FIRST).await;
    {
        let other = agent("s");
        let s = Server::signed(fake.clone(), other).await;
        assert_eq!(s.call(&["list"]).await["sessions"], json!([]));
        s.refuse(CREATE, "operation").await;
        s.refuse(FIRST, "operation").await;
        s.refuse(&["history", "s"], "session").await;
        s.refuse(&["reasons", "s"], "session").await;
        s.refuse(&["lookup", "s", "c"], "session").await;
        s.refuse(SECOND, "session").await;
        s.refuse(APPROVE, "session").await;
        s.refuse(&["stop", "stop", "s", "p"], "session").await;
    }
    let person = Server::signed(
        fake.clone(),
        Caller::Person {
            subject: "origin".into(),
        },
    )
    .await;
    person.accept(&["create", "other", "t", "fixture"]).await;
    let again = Server::signed(fake, agent("origin")).await;
    again.accept(FIRST).await;
    again.refuse(APPROVE, "caller").await;
    person.accept(APPROVE).await;
    assert_eq!(again.page("history").await.len(), 1);
}

#[tasks::test]
async fn empty_identity_and_forged_request_fields_are_refused() {
    let fake = Fake::new("fixture".into(), Fixture::Normal);
    for invalid in [
        agent(""),
        agent("invalid session"),
        Caller::Person {
            subject: " ".into(),
        },
    ] {
        Server::signed(fake.clone(), invalid)
            .await
            .refuse(CREATE, "caller")
            .await;
    }
    let s = Server::signed(fake.clone(), agent("origin")).await;
    let client = net::client(None).no_proxy().build().unwrap();
    let command = json!({"tag":"create","operation":"c","session":"s","provider":"fixture","first":"by: person"});
    for field in ["caller", "by", "agent_session"] {
        let mut forged = command.clone();
        forged[field] = json!("person");
        let res = client
            .post(format!("http://{}{PATH}", s.endpoint))
            .header("content-type", "application/json")
            .body(forged.to_string())
            .send()
            .await
            .unwrap();
        assert!(res.status().is_client_error());
    }
    let res = client
        .post(format!("http://{}{PATH}", s.endpoint))
        .header("content-type", "application/json")
        .header("x-caller", "person")
        .body(command.to_string())
        .send()
        .await
        .unwrap();
    assert!(res.status().is_success());
    assert_eq!(s.page("history").await[0]["text"], "by: person");
    let person = Server::signed(
        fake,
        Caller::Person {
            subject: "origin".into(),
        },
    )
    .await;
    assert_eq!(person.page("history").await[0]["text"], "by: person");
    person
        .refuse(&["prompt", "foreign", "s", "no"], "session")
        .await;
}

fn person() -> Caller {
    Caller::Person {
        subject: "operator".into(),
    }
}

#[tasks::test]
async fn a_person_resumes_a_stopped_queue_without_replaying() {
    let s = Server::signed(Fake::new("fixture".into(), Fixture::Normal), person()).await;
    s.accept(CREATE).await;
    s.accept(FIRST).await;
    s.accept(&["stop", "halt", "s", "p"]).await;
    s.accept(SECOND).await;
    assert_eq!(s.page("history").await[1]["state"]["tag"], "held");
    s.refuse(
        &["approve", "early", "s", "q", "allow", "1", "2"],
        "request",
    )
    .await;
    s.accept(&["resume", "go", "s"]).await;
    s.accept(&["resume", "go", "s"]).await;
    let rows = s.page("history").await;
    assert_eq!(rows[0]["state"]["tag"], "kept");
    assert_eq!(rows[1]["state"]["reason"]["tag"], "approval");
}

#[tasks::test]
async fn a_person_can_see_and_approve_agent_work() {
    let fake = Fake::new("fixture".into(), Fixture::Normal);
    let a = Server::signed(fake.clone(), agent("client")).await;
    let p = Server::signed(fake, person()).await;
    a.accept(CREATE).await;
    a.accept(FIRST).await;
    assert_eq!(p.call(&["list"]).await["sessions"][0]["session"], "s");
    a.refuse(APPROVE, "caller").await;
    p.accept(APPROVE).await;
    assert_eq!(a.page("history").await[0]["state"]["tag"], "delivered");
}

#[test]
fn an_unknown_start_is_bound_to_session_not_operation() {
    let req = serde_json::from_value(
        json!({"tag":"create","operation":"c","session":"s","provider":"fixture"}),
    )
    .unwrap();
    for (attempt, link, ok) in [
        ("start:one", "/sessions/s", true),
        ("c", "/sessions/other", false),
    ] {
        let reply:Response=serde_json::from_value(json!({"tag":"accepted","operation":"c","session":"s","start":{"tag":"unknown","attempt_id":attempt,"link":link}})).unwrap();
        assert_eq!(reply.matches_request(&req), ok);
    }
}
#[test]
fn starts_give_reasons() {
    for tag in ["waiting", "held", "refused", "starting"] {
        let mut start = json!({"tag":tag,"reason":"capacity"});
        if tag == "starting" {
            start["attempt_id"] = json!("a");
        }
        let req = serde_json::from_value(json!({"tag":"list"})).unwrap();
        let r:Response=serde_json::from_value(json!({"tag":"listing","sessions":[{"session":"s","provider":"fixture","title":"s","created_ms":0,"changed_ms":0,"last":0,"activity":"idle","approvals":0,"questions":0,"queued":0,"start":start}]})).unwrap();
        assert!(r.matches_request(&req));
    }
}
#[test]
fn sent_and_held_are_distinct() {
    for state in [
        json!({"tag":"running"}),
        json!({"tag":"ended","reason":"worker exited"}),
        json!({"tag":"held","reason":"needs review"}),
    ] {
        let item: service::generated::Visible = serde_json::from_value(state.clone()).unwrap();
        assert_eq!(serde_json::to_value(item).unwrap(), state);
    }
    assert!(
        serde_json::from_value::<service::generated::Visible>(json!({"tag":"held","reason":" "}))
            .is_err()
    );
}

#[derive(Clone)]
struct Probe(
    Arc<tokio::sync::Notify>,
    Arc<tokio::sync::Notify>,
    Arc<AtomicUsize>,
);
impl service::http::Backend for Probe {
    async fn execute(
        &self,
        _: Caller,
        req: service::generated::Request,
    ) -> Result<Response, service::generated::Problem> {
        use service::generated::*;
        if let Request::Create(_) = req {
            self.0.notify_one();
            self.1.notified().await;
            self.2.fetch_add(1, Ordering::SeqCst);
            return Err(service::problem("session", "finished", "s"));
        }
        let mut reply:Response=serde_json::from_value(json!({"tag":"record","summary":{"session":"s","provider":"fixture","title":"s","created_ms":0,"changed_ms":0,"last":0,"activity":"idle","approvals":0,"questions":0,"queued":0,"start":{"tag":"ready"}},"items":[{"prompt":"long","text":"first","state":{"tag":"delivered","reply":"ok"}},{"prompt":"bad","text":"second","state":{"tag":"kept","reason":"ok"}},{"prompt":"last","text":"third","state":{"tag":"kept","reason":"ok"}}]})).unwrap();
        if let Response::RecordPage(p) = &mut reply {
            if let Visible::Delivered(x) = &mut p.items[0].state {
                x.reply = "🦀".repeat(9000);
            }
            if let Visible::Kept(x) = &mut p.items[1].state {
                x.reason.clear();
            }
        }
        Ok(reply)
    }
}
fn probe() -> Probe {
    Probe(Arc::default(), Arc::default(), Arc::default())
}
#[tasks::test]
async fn a_long_reply_and_a_bad_row_leave_neighbors_visible() {
    let s = Server::serve(router(probe()).layer(axum::Extension(person()))).await;
    let rows = s.page("history").await;
    assert_eq!(
        rows[0]["state"]["reply"].as_str().unwrap().chars().count(),
        8192
    );
    assert_eq!(rows[0]["state"]["reference"], "/sessions/s/replies/long");
    assert_eq!(rows[1]["state"]["tag"], "held");
    assert_eq!(rows[1]["text"], "second");
    assert_eq!(rows[2]["text"], "third");
}
#[tasks::test]
async fn disconnect_never_cancels_an_admitted_command() {
    let backend = probe();
    let s = Server::serve(router(backend.clone()).layer(axum::Extension(person()))).await;
    let c = s.cli(CREATE);
    let task = tokio::spawn(c.execute());
    backend.0.notified().await;
    task.abort();
    let _ = task.await;
    clock::sleep(std::time::Duration::from_millis(50)).await;
    backend.1.notify_one();
    clock::sleep(std::time::Duration::from_millis(50)).await;
    assert_eq!(backend.2.load(Ordering::SeqCst), 1);
}
#[test]
fn cli_parses_wait_and_resume() {
    for args in [vec!["wait", "s", "p"], vec!["resume", "go", "s"]] {
        assert!(
            Cli::try_parse_from(
                ["cli", "--endpoint", "127.0.0.1:1234"]
                    .into_iter()
                    .chain(args)
            )
            .is_ok()
        );
    }
}

#[tasks::test]
async fn wait_follows_only_its_prompt_and_never_sends() {
    let s = Server::fixture(Fixture::Normal).await;
    s.accept(CREATE).await;
    s.accept(FIRST).await;
    s.accept(SECOND).await;
    let wait = s.cli(&["wait", "s", "p", "--seconds", "4"]).output();
    let change = async {
        clock::sleep(std::time::Duration::from_millis(100)).await;
        s.accept(APPROVE).await;
    };
    let (result, ()) = tokio::join!(wait, change);
    let (code, row) = result.unwrap();
    assert_eq!(code, 0);
    assert_eq!(row["prompt"], "p");
    assert_eq!(row["state"]["tag"], "delivered");
    assert_eq!(
        s.cli(&["wait", "s", "q", "--seconds", "1"])
            .output()
            .await
            .unwrap()
            .0,
        3
    );
    s.accept(&["stop", "end", "s", "q"]).await;
    let (code, row) = s.cli(&["wait", "s", "q"]).output().await.unwrap();
    assert_eq!(code, 2);
    assert_eq!(row["text"], "two");
    assert_eq!(s.page("history").await.len(), 2);
}

#[tasks::test]
async fn prompt_and_resume_retry_only_explicit_contention_and_stop_after_three_posts() {
    check_contention(
        FIRST,
        json!({"tag":"prompt","operation":"p","session":"s","text":FIRST[3]}),
    )
    .await;
    check_contention(
        &["resume", "p", "s"],
        json!({"tag":"resume","operation":"p","session":"s"}),
    )
    .await;
}

async fn check_contention(args: &[&str], request: Value) {
    for (status, reason, succeed, expected) in [
        (409, "session busy", true, 3),
        (409, "session changed", false, 3),
        (409, "something else", false, 1),
        (500, "session busy", false, 1),
    ] {
        let seen = Arc::new(AtomicUsize::new(0));
        let count = seen.clone();
        let request = request.clone();
        let server = Server::serve(Router::new().route(PATH, post(move |body: String| {
            let n = count.fetch_add(1, Ordering::SeqCst);
            assert_eq!(serde_json::from_str::<Value>(&body).unwrap(), request);
            async move {
                if succeed && n == 2 {
                    return (axum::http::StatusCode::OK, json!({"tag":"accepted","session":"s","operation":"p"}).to_string());
                }
                (axum::http::StatusCode::from_u16(status).unwrap(),
                    json!({"tag":"error","field":"operation","value":"","rule":format!("not accepted: {reason}, retry with the same operation ID")}).to_string())
            }
        }))).await;
        let result = server.cli(args).execute().await;
        assert_eq!(seen.load(Ordering::SeqCst), expected);
        match (status, succeed) {
            (500, _) => assert!(result.is_err()),
            (_, true) => assert!(matches!(result, Ok(Response::Accepted(_)))),
            _ => assert!(matches!(result, Ok(Response::Problem(_)))),
        }
    }
}

#[tasks::test]
async fn create_sends_the_project_separately_from_the_first_prompt() {
    let s = Server::fixture(Fixture::Normal).await;
    // A fixture has no Machine, so project Create must reach its explicit refusal.
    s.refuse(
        &["create", "c", "s", "fixture", "--project", "demo", "first"],
        "project",
    )
    .await;
}
