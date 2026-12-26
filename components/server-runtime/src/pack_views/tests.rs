use super::*;
use crate::actor_runtime::tests as actors;
use crate::home_admission::{AdmissionOrigin, SessionCreateRequest};
use std::path::PathBuf;

const DESCRIPTOR: &[u8] =
    include_bytes!("687a5ed21b8f5568ba5c89c1138077e05fb3d4f1379a178548e00fdb2e57a115.json");

// Remember every marker ever seen, including across requests if the host
// accidentally reuses an isolate. Return the actual data the worker saw.
const ECHO: &str = r#"
let seen = [];
export default { async fetch(request) {
  const path = new URL(request.url).pathname;
  if (path === "/healthz") return new Response("ok");
  if (path !== "/view" || request.method !== "POST") return new Response(null,{status:400});
  const body = await request.json();
  if (Object.keys(body).length !== 2 || !Number.isSafeInteger(body.nowMs))
    return new Response(null,{status:400});
  for (const row of body.facts) {
    if (Object.keys(row).length !== 1) return new Response(null,{status:400});
    seen.push(row.label);
  }
  return Response.json({labels:seen,ratio:0.125});
}}"#;

fn binary() -> PathBuf {
    std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|dir| dir.join("workerd"))
        .find(|path| path.is_file())
        .expect("pinned workerd required")
}

impl View {
    pub(crate) async fn test_fixture() -> anyhow::Result<std::sync::Arc<Self>> {
        Ok(std::sync::Arc::new(
            Self::prepare(&binary(), ECHO.into(), DESCRIPTOR, 64).await?,
        ))
    }
}

#[tokio::test]
async fn view_comparison_scopes_snapshots_and_releases_the_slot() -> anyhow::Result<()> {
    use super::reader::Reader;
    let view = View::test_fixture().await?;
    let first = Reader::begin(&view, "owner", 7)?;
    let second = Reader::begin(&view, "owner", 7)?;
    assert!(Reader::begin(&view, "owner", 7).is_err());
    assert!(first.answer(row("other", "private")).await.is_err());
    let third = Reader::begin(&view, "owner", 7)?;
    assert_eq!(
        second.answer(row("owner", "allowed")).await?,
        json!({"labels":["allowed"],"ratio":0.125})
    );
    let counts = std::sync::Arc::new(Comparisons::default());
    third.compare(
        "example",
        row("owner", "different"),
        json!({"labels":["allowed"],"ratio":0.125}),
        counts.clone(),
    );
    let _both = tokio::time::timeout(DEADLINE, view.slots.acquire_many(2)).await??;
    assert_eq!(
        counts.counts(),
        Counts {
            different: 1,
            ..Counts::default()
        }
    );
    Ok(())
}

fn principal(id: &str) -> ProductPrincipal {
    ProductPrincipal {
        user_id: id.to_owned(),
        ..crate::product_auth::local_product_principal()
    }
}

fn row(user: &str, label: &str) -> Fact {
    Fact::new(user.into(), json!({"label":label}))
}

async fn query(view: &View, user: &str) -> Result<Value, Unavailable> {
    View::answer(Some(view), &principal(user), async |scope| {
        assert_eq!(scope, user);
        Ok(vec![
            row("left", "marker-one"),
            row("right", "marker-two"),
            row("", "unowned"),
            row("left", "marker-three"),
        ])
    })
    .await
}

#[tokio::test]
async fn separate_processes_filter_before_delivery_even_for_an_owner() -> anyhow::Result<()> {
    let view = View::prepare(&binary(), ECHO.into(), DESCRIPTOR, 64).await?;
    let left = json!({"labels":["marker-one","marker-three"],"ratio":0.125});
    let right = json!({"labels":["marker-two"],"ratio":0.125});
    assert_eq!(query(&view, "left").await?, left);
    assert_eq!(query(&view, "right").await?, right);
    let (a, b) = tokio::join!(query(&view, "left"), query(&view, "right"));
    assert_eq!(a?, left);
    assert_eq!(b?, right);
    assert_eq!(
        query(&view, "neither").await?,
        json!({"labels":[],"ratio":0.125})
    );
    Ok(())
}

#[tokio::test]
async fn stopped_or_saturated_views_do_not_block_session_turns() -> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    let host = actors::open(root.path()).await?;
    let user = principal("left");
    assert_unavailable(
        View::answer(None, &user, async |_| -> Result<Vec<Fact>, Unavailable> {
            panic!("no read")
        })
        .await,
    );
    let create = SessionCreateRequest {
        create_request_id: "create",
        actor_id: "session",
        workspace: "workspace",
        day_key: "today",
        budget_minor: 4,
        created_at_ms: chrono::Utc::now().timestamp_millis(),
    };
    let receipt = host.admit_session("owner/session", &create, AdmissionOrigin::LocalLoopback)?;
    assert_eq!(receipt.revision, 1);
    let view = View::prepare(&binary(), ECHO.into(), DESCRIPTOR, 64).await?;
    let _all_slots = view.slots.acquire_many(2).await?;
    assert_unavailable(query(&view, "left").await);
    let next = actors::request(1, "session", "still-running", 1);
    assert_eq!(host.turn(&next).await?.revision, 2);
    host.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn deadline_covers_reads_and_releases_capacity() -> anyhow::Result<()> {
    let view = View::prepare(&binary(), ECHO.into(), DESCRIPTOR, 64).await?;
    tokio::time::pause();
    let start = tokio::time::Instant::now();
    let answer = View::answer(Some(&view), &principal("left"), async |_| {
        std::future::pending().await
    })
    .await;
    assert_unavailable(answer);
    assert!(start.elapsed() >= DEADLINE);
    assert_eq!(view.slots.available_permits(), 2);
    Ok(())
}

#[tokio::test]
async fn failures_are_opaque_and_worker_limits_are_host_owned() -> anyhow::Result<()> {
    for memory in [0, 65] {
        assert!(
            View::prepare(&binary(), ECHO.into(), DESCRIPTOR, memory)
                .await
                .is_err()
        );
    }
    assert!(
        View::prepare(&binary(), "x".repeat(300 * 1024 + 1), DESCRIPTOR, 64)
            .await
            .is_err()
    );
    for body in [
        "throw new Error('marker-one');",
        "return Response.json({labels:[],effects:[1]});",
        "return new Response('x'.repeat(1048577));",
        "return new Response('marker-one',{status:503});",
    ] {
        let module = ECHO.replace("return Response.json({labels:seen,ratio:0.125});", body);
        let view = View::prepare(&binary(), module, DESCRIPTOR, 64).await?;
        assert_unavailable(query(&view, "left").await);
    }
    Ok(())
}

#[test]
fn redaction_is_closed_and_only_visible_rows_count() -> anyhow::Result<()> {
    let contract = contract::Contract::parse(DESCRIPTOR)?;
    let private = || json!({"label":"shown","private":"hidden"});
    let command = contract.command(
        "left",
        vec![Fact::new("other".into(), private()), row("left", "shown")],
        7,
    )?;
    assert_eq!(
        wire::parse(&command)?,
        json!({"facts":[{"label":"shown"}],"nowMs":7})
    );
    assert!(
        contract
            .command("left", vec![Fact::new("left".into(), private())], 7)
            .is_err()
    );
    assert!(
        contract
            .command("left", (0..=ROWS).map(|_| row("left", "a")).collect(), 7)
            .is_err()
    );
    // The code-point limit is satisfied, but the encoded bytes exceed 1 MiB.
    let label = "😀".repeat(200);
    assert!(
        contract
            .command("left", (0..1500).map(|_| row("left", &label)).collect(), 7)
            .is_err()
    );
    Ok(())
}

#[test]
fn malformed_answers_and_untrusted_descriptors_fail_closed() -> anyhow::Result<()> {
    let contract = contract::Contract::parse(DESCRIPTOR)?;
    for bad in [
        r#"{"labels":[],"ratio":1e400}"#,
        r#"{"labels":[],"ratio":NaN}"#,
        r#"{"labels":[],"ratio":null}"#,
        r#"{"labels":[],"ratio":1,"\u0072atio":2}"#,
        r#"{"labels":[],"state":{}}"#,
        r#"{"labels":[1]}"#,
        r#"{"labels":[]} {}"#,
    ] {
        assert_unavailable(contract.answer(bad.as_bytes()));
    }
    assert!(contract.answer(&vec![b' '; BODY + 1]).is_err());
    assert!(contract::Contract::parse(&vec![b' '; 256 * 1024 + 1]).is_err());
    for bad in [
        json!({"kind":"finite"}),
        json!({"kind":"ref","item":"Ratio"}),
        json!({"kind":"ref","item":"Label"}),
        json!({"kind":"list","item":"Absent","max":1}),
        json!({"kind":"number"}),
    ] {
        let mut d = wire::parse(DESCRIPTOR)?;
        d["types"]["Label"] = bad;
        assert!(contract::Contract::parse(&serde_json::to_vec(&d)?).is_err());
    }
    Ok(())
}

#[tokio::test]
async fn framing_rejects_truncation_and_overflow() {
    for field in [
        "Content-Length: 3",
        "Content-Length: 1048577",
        "Content-Length: 2\r\nContent-Length: 2",
        "Transfer-Encoding: chunked",
        "X: value",
    ] {
        let response = format!("HTTP/1.1 200 OK\r\n{field}\r\n\r\n{{}}");
        assert_unavailable(worker::response(response.as_bytes()).await);
    }
}

#[test]
fn tagged_answers_check_optional_maps_and_canonical_scalars() -> anyhow::Result<()> {
    let mut d = wire::parse(DESCRIPTOR)?;
    let types = &mut d["types"];
    types["Answer"] = json!({"kind":"union","variants":["ResultRow"]});
    types["ResultRow"] = json!({"kind":"object","fields":[
        {"name":"tag","type":"Tag","optional":false},
        {"name":"data","type":"Entries","optional":false},
        {"name":"rating","type":"Ratio","optional":true}
    ]});
    types["Tag"] = json!({"kind":"const","value":"result"});
    types["Entries"] = json!({"kind":"map","item":"Optional","max":2});
    types["Optional"] = json!({"kind":"nullable","item":"Count"});
    types["Count"] = json!({"kind":"int64"});
    let contract = contract::Contract::parse(&serde_json::to_vec(&d)?)?;
    let valid = json!({"tag":"result","data":{"a":"-2","b":null},"rating":0.25});
    assert_eq!(contract.answer(&serde_json::to_vec(&valid)?)?, valid);
    for data in [
        json!({"constructor":"1"}),
        json!({"a":"-0"}),
        json!({"a":"9223372036854775808"}),
        json!({"a":1.25}),
        json!({"a":null,"b":null,"c":null}),
    ] {
        assert!(
            contract
                .check("Answer", &json!({"tag":"result","data":data}))
                .is_err()
        );
    }
    assert!(
        contract
            .check("Answer", &json!({"tag":"foreign","data":{}}))
            .is_err()
    );
    Ok(())
}

fn assert_unavailable<T: std::fmt::Debug>(result: Result<T, Unavailable>) {
    let error = result.unwrap_err();
    assert_eq!(error.to_string(), "view unavailable");
    assert_eq!(format!("{error:?}"), "Unavailable");
}

#[test]
fn wire_failure_retains_the_source_for_the_host() {
    let error = wire::parse(b"{").unwrap_err();
    let cause = std::error::Error::source(&error).unwrap();
    assert!(cause.is::<serde_json::Error>());
    assert_eq!(error.to_string(), "view unavailable");
    assert_eq!(format!("{error:?}"), "Unavailable");
}
