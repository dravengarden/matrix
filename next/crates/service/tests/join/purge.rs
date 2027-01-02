use super::*;
use idle_recovery::*;
use projects::reply;
use trash::{change, refused, soon};

const SECRET: &str = "only-in-the-deleted-session";

fn person() -> String {
    format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n")
}
async fn trash_api(host: &Process, ask: &Value) -> Result<(u16, Value)> {
    let (status, body) = host
        .request("/v1/trash", Some(&ask.to_string()), &person())
        .await?;
    Ok((status, serde_json::from_str(&body)?))
}
/// `seen` is what the row said of its move and of all that it holds.
fn plan(operation: &str, s: &str, seen: &Value) -> Value {
    json!({"tag":"erase","operation":operation,"sessions":[
        {"session":s,"version":seen["version"],"content":seen["content"]}]})
}
async fn erase(host: &Process, s: &str, version: &Value) -> Result<Value> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let ask = plan(&format!("erase-{n}"), s, version);
    let (status, body) = trash_api(host, &ask).await?;
    ensure!(status == 200, "{status} {body}");
    Ok(body)
}
async fn kept(host: &Process, s: &str, version: &Value, why: &str) -> Result<()> {
    let answer = erase(host, s, version).await?;
    ensure!(
        answer["done"] == false
            && answer["gone"] == json!([])
            && answer["kept"][0]["session"] == s
            && answer["kept"][0]["reason"]
                .as_str()
                .is_some_and(|r| r.contains(why)),
        "{answer}"
    );
    Ok(())
}
/// The same once the service has heard of all that goes before it.
async fn at_last(host: &Process, s: &str, why: &str) -> Result<()> {
    awaited(async {
        while kept(host, s, &version(host, s).await?, why).await.is_err() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        Ok(())
    })
    .await
}
/// The service may still be writing what follows from the last command.
async fn version(host: &Process, s: &str) -> Result<Value> {
    let ask = json!({"tag":"history","session":s});
    let mut last = Value::Null;
    for _ in 0..50 {
        let page = api_reading(host, &ask, "trash_kept").await?;
        let row = &page["summary"];
        let now = json!({"version":row["trash_version"],"content":row["trash_content"]});
        if now == last {
            break;
        }
        last = now;
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Ok(last)
}
/// Gone as soon as its worker has ended.
async fn erased(host: &Process, s: &str) -> Result<Value> {
    awaited(async {
        loop {
            let at = version(host, s).await?;
            let answer = erase(host, s, &at).await?;
            if answer["gone"] != json!([]) {
                return Ok(answer);
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
}
async fn put(host: &Process, data: &str) -> Result<String> {
    let digest = format!("{:x}", Sha256::digest(data));
    let mut stream = TcpStream::connect(host.addr).await?;
    let request = format!(
        "PUT /v1/uploads/{digest} HTTP/1.1\r\nHost: {NAME}\r\n{}Content-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{data}",
        person(),
        data.len()
    );
    stream.write_all(request.as_bytes()).await?;
    let mut text = String::new();
    stream.read_to_string(&mut text).await?;
    ensure!(text.starts_with("HTTP/1.1 200"), "{text}");
    Ok(digest)
}
async fn upload(host: &Process, digest: &str) -> Result<u16> {
    let path = format!("/v1/uploads/{digest}");
    Ok(host.request(&path, None, &person()).await?.0)
}

type Rows = std::collections::BTreeMap<String, Vec<String>>;
/// Every row of the ledger as text, by table.
fn rows(root: &Path) -> Result<Rows> {
    let db = rusqlite::Connection::open_with_flags(
        root.join("ledger/ledger.sqlite"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?;
    db.busy_timeout(Duration::from_secs(5))?;
    let names = db
        .prepare("SELECT name FROM sqlite_schema WHERE type='table'")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<Vec<String>>>()?;
    let mut all = Rows::new();
    for name in names {
        let mut stmt = db.prepare(&format!("SELECT * FROM \"{name}\""))?;
        let width = stmt.column_count();
        let mut found = stmt.query([])?;
        let list = all.entry(name).or_default();
        while let Some(row) = found.next()? {
            let mut text = String::new();
            for i in 0..width {
                use rusqlite::types::ValueRef as V;
                match row.get_ref(i)? {
                    V::Text(b) | V::Blob(b) => text += &String::from_utf8_lossy(b),
                    other => text += &format!("{other:?}"),
                }
                text.push('|');
            }
            list.push(text);
        }
        list.sort();
    }
    Ok(all)
}
/// What the service noted of conversations that the provider still has.
pub(super) fn remains(root: &Path) -> Result<Vec<Value>> {
    let db = rusqlite::Connection::open_with_flags(
        root.join("ledger/ledger.sqlite"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?;
    db.busy_timeout(Duration::from_secs(5))?;
    db.prepare("SELECT body FROM service_about_layout WHERE owner GLOB 'provider-conversation*' ORDER BY owner")?
        .query_map([], |r| r.get::<_, String>(0))?
        .map(|body| Ok(serde_json::from_str(&body?)?))
        .collect()
}
/// What names this session, by table.
fn naming(root: &Path, session: &str) -> Result<Vec<String>> {
    Ok(rows(root)?
        .into_iter()
        .filter(|(_, rows)| rows.iter().any(|r| r.contains(session)))
        .map(|(name, _)| name)
        .collect())
}
/// Rows of other sessions, without those that every write changes.
fn others(root: &Path, session: &str) -> Result<Rows> {
    let mut all = rows(root)?;
    for name in [
        "home",
        "service_tree_names",
        "service_deletions",
        "sqlite_sequence",
    ] {
        all.remove(name);
    }
    // The target of an attempt names the session only through the attempt.
    let own: Vec<String> = all
        .get("attempts")
        .into_iter()
        .flatten()
        .filter(|r| r.contains(&format!("|{session}|")))
        .filter_map(|r| Some(r.split_once('|')?.0.to_owned()))
        .collect();
    for rows in all.values_mut() {
        rows.retain(|r| !r.contains(session) && !own.iter().any(|id| r.starts_with(id)));
    }
    all.retain(|_, rows| !rows.is_empty());
    Ok(all)
}
fn mentions(root: &Path, text: &str) -> Result<bool> {
    for file in ["ledger.sqlite", "ledger.sqlite-wal"] {
        let bytes = fs::read(root.join("ledger").join(file))?;
        if bytes.windows(text.len()).any(|w| w == text.as_bytes()) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The first turn has ended.
async fn shelf() -> Result<Lab> {
    let mut l = lab_with(600_000, false, true).await?;
    finish(&mut l).await?;
    mute::ended(&l.host, 0).await?;
    l.host.child.kill().await?;
    let mut cfg: Value = serde_json::from_slice(&fs::read(&l.cfg)?)?;
    cfg["folders"] = json!(true);
    cfg["rename"] = json!(true);
    fs::write(&l.cfg, cfg.to_string())?;
    let alive = vec![worker(&l.start, 4)];
    again(&mut l, alive).await?;
    Ok(l)
}
/// The other session shares one attachment and has a draft, a title and a folder.
async fn two(l: &mut Lab) -> Result<(String, String)> {
    let own = put(&l.host, SECRET).await?;
    let shared = put(&l.host, "shared picture").await?;
    let picture = |digest: &str| json!({"type":"file","digest":digest,"name":"note"});
    let mut prompt = more("second");
    prompt["text"] = json!(format!("{SECRET} words"));
    prompt["content"] = json!([picture(&own), picture(&shared)]);
    soon(&l.host, &prompt).await?;
    let sent = workers::next(&mut l.ws, "prompt").await?;
    let id = &sent["command_id"];
    for (seq, body) in [
        (
            5,
            json!({"event":"turn_started","command_id":id,"turn_id":id}),
        ),
        (
            6,
            json!({"event":"update","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":format!("{SECRET} answer")}}}),
        ),
        (
            7,
            json!({"event":"turn_ended","turn_id":id,"stop_reason":"EndTurn"}),
        ),
    ] {
        event(&mut l.ws, seq, body).await?;
    }
    let mut other = create("n-b");
    other.as_object_mut().context("create")?.remove("first");
    api(&l.host, &other).await?;
    api(
        &l.host,
        &json!({"tag":"save_draft","session":"n-b","operation":"note","text":"mine","content":[picture(&shared)]}),
    )
    .await?;
    for (n, change) in [
        json!({"tag":"create","id":"f1","name":"Work"}),
        json!({"tag":"file","sessions":["n-a","n-b"],"folder":"f1"}),
        json!({"tag":"sort_sessions","order":["n-b","n-a"]}),
    ]
    .iter()
    .enumerate()
    {
        let body = json!({"operation":format!("f-{n}"),"change":change}).to_string();
        let (status, body) = l
            .host
            .request("/v1/folders", Some(&body), &person())
            .await?;
        assert_eq!(status, 200, "{body}");
    }
    Ok((own, shared))
}

/// After Trash the worker leaves. The next session then takes its place.
async fn rest(l: &mut Lab, seq: u64) -> Result<()> {
    soon(&l.host, &change("trash", "away")).await?;
    workers::next(&mut l.ws, "hibernate_session").await?;
    let at = version(&l.host, "n-a").await?;
    kept(&l.host, "n-a", &at, "still ending").await?;
    send(
        &mut l.ws,
        json!({"type":"snapshot","worker":slept(&l.start,seq)}),
    )
    .await
}

async fn wait_for(root: &Path, table: &str, count: usize) -> Result<()> {
    awaited(async {
        while rows(root)?.get(table).map_or(0, Vec::len) != count {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        Ok::<_, anyhow::Error>(())
    })
    .await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn a_deleted_session_leaves_only_its_reserved_id() -> Result<()> {
    let mut l = shelf().await?;
    let (own, shared) = two(&mut l).await?;
    let token = admin(&l.cfg, "issue", "session", "n-a").await?;
    let agent = format!("Authorization: Bearer {token}\r\n");
    kept(
        &l.host,
        "n-a",
        &json!({"version":1,"content":1}),
        "no longer in Trash",
    )
    .await?;
    kept(
        &l.host,
        "n-none",
        &json!({"version":1,"content":1}),
        "already deleted",
    )
    .await?;
    rest(&mut l, 7).await?;
    let next = workers::next(&mut l.ws, "ensure_session").await?;
    assert_eq!(next["session"]["session_id"], "n-b");
    // A free place does not prove the old exit is in the transcript.
    // Read the confirmation only after that final content change.
    confirmed_sleep(l.root()).await?;
    // Finish the other worker's start before comparing all its rows. Its
    // own startup writes service_activity independently of deletion.
    let mut worker = snapshot(&next);
    worker["worker_epoch"] = json!("other");
    worker["generation"] = next["session"]["generation"].clone();
    send(&mut l.ws, json!({"type":"snapshot","worker":worker})).await?;
    send(&mut l.ws, json!({"type":"worker_event","session_id":"n-b","worker_epoch":"other","runtime_seq":1,"event":{"event":"status","state":"running"}})).await?;
    awaited(async {
        while history(&l.host, "n-b").await?["summary"]["last"] != 1 {
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
        Ok::<_, anyhow::Error>(())
    })
    .await
    .context("waiting for the second worker's status")?;
    let at = version(&l.host, "n-a").await?;
    let ask = plan("one", "n-a", &at).to_string();
    for headers in [agent.as_str(), ""] {
        let (status, body) = l.host.request("/v1/trash", Some(&ask), headers).await?;
        assert!(status == 403 || status == 401, "{status} {body}");
    }
    kept(
        &l.host,
        "n-a",
        &json!({"version":at["version"].as_u64().context("version")? + 1,"content":at["content"]}),
        "as it was shown",
    )
    .await?;
    kept(&l.host, "n-b", &at, "no longer in Trash").await?;
    assert!(mentions(l.root(), SECRET)?);
    let before = others(l.root(), "n-a")?;

    let answer = erase(&l.host, "n-a", &at).await?;
    assert_eq!(
        answer["gone"],
        json!([{"session":"n-a","archived":false}]),
        "{answer}"
    );
    assert_eq!(answer["kept"], json!([]));
    assert_eq!(answer["retention"], json!({"revision":0,"days":30}));
    // The same question again gives the same answer, another one finds nothing.
    kept(&l.host, "n-a", &at, "already deleted").await?;
    let gone = json!({"tag":"gone","sessions":["n-a","n-b"]});
    assert_eq!(trash_api(&l.host, &gone).await?.1["gone"], answer["gone"]);

    let mut after = others(l.root(), "n-a")?;
    let mut expected = before;
    let order = after.remove("service_orders").context("order")?;
    expected.remove("service_orders");
    assert_eq!(order, [r#"sessions|["n-b"]|"#]);
    let private = |digest: &str, rows: &mut Rows| {
        if let Some(list) = rows.get_mut("service_uploads") {
            list.retain(|r| !r.starts_with(digest));
        }
    };
    private(&own, &mut expected);
    // Reservations of the deleted one keep a number only.
    for name in ["log", "effects", "deliveries", "attempts", "link_private"] {
        expected.remove(name);
        after.remove(name);
    }
    assert_eq!(after, expected);
    assert_eq!(upload(&l.host, &own).await?, 404);
    assert_eq!(upload(&l.host, &shared).await?, 200);
    assert!(!mentions(l.root(), SECRET)?, "content is left in the file");

    // The Machine hears of it, and then nothing is left to do.
    let stop = stopped(&mut l.ws).await?;
    assert_eq!(stop["session_id"], "n-a");
    send(&mut l.ws, json!({"type":"command_ack","command_id":stop["command_id"],"session_id":"n-a","accepted":true})).await?;
    wait_for(l.root(), "service_deletions", 0).await?;
    let left = naming(l.root(), "n-a")?;
    let allowed = [
        "attempts",
        "deliveries",
        "effects",
        "log",
        // Where its conversation is, see `remains`.
        "service_about_layout",
        "service_trash_plans",
        "service_tree_names",
        "snapshots",
    ];
    assert!(
        left.iter().all(|t| allowed.contains(&t.as_str())),
        "{left:?}"
    );

    // A late frame, the old name, and its own program change nothing.
    event(&mut l.ws, 8, json!({"event":"status","state":"running"})).await?;
    send(
        &mut l.ws,
        json!({"type":"snapshot","worker":slept(&l.start,8)}),
    )
    .await?;
    refused(&l.host, &create("n-a"), "deleted permanently").await?;
    refused(&l.host, &more("again"), "unknown session").await?;
    let (status, body) = l
        .host
        .request(service::PATH, Some(&create("n-c").to_string()), &agent)
        .await?;
    assert!(status == 409 || status == 401, "{status} {body}");
    let page = history(&l.host, "n-b").await?;
    assert_eq!(page["summary"]["drafts"], 1, "{page}");
    assert_eq!(naming(l.root(), "n-a")?, left);
    let mut l = l;
    again(&mut l, vec![]).await?;
    refused(&l.host, &create("n-a"), "deleted permanently").await?;
    assert_eq!(naming(l.root(), "n-a")?, left);
    l.host.stop().await
}
async fn again(l: &mut Lab, inventory: Vec<Value>) -> Result<()> {
    trash::again(l, true, inventory).await
}

/// The person saw it without the draft that another device then left in it.
#[tokio::test]
#[ignore = "staged Pack"]
async fn what_came_after_the_question_stays() -> Result<()> {
    let mut l = shelf().await?;
    two(&mut l).await?;
    rest(&mut l, 7).await?;
    workers::next(&mut l.ws, "ensure_session").await?;
    // At rest the number stays, or nothing could ever be deleted.
    tokio::time::sleep(Duration::from_secs(1)).await;
    let at = version(&l.host, "n-a").await?;
    history(&l.host, "n-a").await?;
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(version(&l.host, "n-a").await?, at);
    // No device adds a text there, also one that was offline until now.
    let restore = "this session is in Trash, restore it first";
    let late = json!({"tag":"save_draft","session":"n-a","operation":"late","text":"keep me"});
    refused(&l.host, &late, restore).await?;
    refused(&l.host, &more("late"), restore).await?;
    let late = json!({"operation":"late","session":"n-a","text":"keep me",
        "schedule":{"fire_at_ms":9_000_000_000_000_u64,"delivery":"back"}});
    let (status, body) = l
        .host
        .request("/v1/drafts/time", Some(&late.to_string()), &person())
        .await?;
    ensure!(
        status == 404 || (status == 409 && body.contains(restore)),
        "{status} {body}"
    );
    assert!(!mentions(l.root(), "keep me")?);
    assert_eq!(version(&l.host, "n-a").await?, at);
    // A restart takes nothing from its waiting time. A new name begins it again.
    let waited = |page: &Value| page["summary"]["trash_waited_ms"].as_u64();
    let days = 5 * 86_400_000;
    l.host.child.kill().await?;
    rusqlite::Connection::open(l.root().join("ledger/ledger.sqlite"))?.execute(
        "UPDATE service_trash_moves SET waited=? WHERE session='n-a'",
        [days],
    )?;
    again(&mut l, vec![]).await?;
    tokio::time::sleep(Duration::from_secs(3)).await;
    let ask = json!({"tag":"history","session":"n-a"});
    assert!(waited(&api_reading(&l.host, &ask, "trash_kept").await?) >= Some(days));
    let at = version(&l.host, "n-a").await?;
    api(
        &l.host,
        &json!({"tag":"rename","session":"n-a","operation":"late","title":"Named"}),
    )
    .await?;
    assert_eq!(
        waited(&api_reading(&l.host, &ask, "trash_kept").await?),
        Some(0)
    );
    kept(&l.host, "n-a", &at, "changed since").await?;
    let now = version(&l.host, "n-a").await?;
    assert_eq!(now["version"], at["version"]);
    let answer = erase(&l.host, "n-a", &now).await?;
    assert_eq!(answer["gone"][0]["session"], "n-a", "{answer}");
    l.host.stop().await
}

/// The service can be killed at any moment. Either all of it is still there
/// or nothing, and asking again finishes the deletion once.
#[tokio::test]
#[ignore = "staged Pack"]
async fn a_kill_during_the_deletion_leaves_all_or_nothing() -> Result<()> {
    let mut whole = 0;
    for wait in [0, 1, 2, 4, 6, 9, 14, 40] {
        let mut l = shelf().await?;
        two(&mut l).await?;
        rest(&mut l, 7).await?;
        workers::next(&mut l.ws, "ensure_session").await?;
        let at = version(&l.host, "n-a").await?;
        let ask = plan("one", "n-a", &at).to_string();
        let mut stream = TcpStream::connect(l.host.addr).await?;
        let request = format!(
            "POST /v1/trash HTTP/1.1\r\nHost: {NAME}\r\n{}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{ask}",
            person(),
            ask.len()
        );
        stream.write_all(request.as_bytes()).await?;
        tokio::time::sleep(Duration::from_millis(wait)).await;
        again(&mut l, vec![]).await?;
        let left = trash_api(&l.host, &json!({"tag":"gone","sessions":["n-a","n-b"]})).await?;
        if left.1["gone"] == json!([]) {
            whole += 1;
            let page = history(&l.host, "n-a").await?;
            assert_eq!(page["items"].as_array().map(Vec::len), Some(2), "{page}");
            assert!(mentions(l.root(), SECRET)?);
        } else {
            assert_eq!(left.1["gone"], json!([{"session":"n-a","archived":false}]));
            // The deletion was decided, but nobody was told yet. A new service
            // overwrites what is left by itself.
            let begun = std::time::Instant::now();
            while mentions(l.root(), SECRET)? {
                assert!(begun.elapsed() < Duration::from_secs(10), "after {wait} ms");
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            eprintln!("after {wait} ms, overwritten {:?} later", begun.elapsed());
        }
        // The receipt says the same, and closes a plan that is still on its way.
        let receipt = trash_api(&l.host, &json!({"tag":"erased","operation":"one"})).await?;
        assert_eq!(
            receipt.1["done"],
            left.1["gone"] != json!([]),
            "{receipt:?}"
        );
        assert_eq!(receipt.1["gone"], left.1["gone"]);
        let late = trash_api(&l.host, &plan("one", "n-a", &at)).await?;
        if receipt.1["done"] == true {
            assert_eq!(late.1, receipt.1);
        } else {
            assert!(
                late.0 == 409 && late.1.to_string().contains("too late"),
                "{late:?}"
            );
            // What was shown before the restart is no longer good.
            kept(&l.host, "n-a", &at, "changed since").await?;
            // The Machine may still be reporting after the restart.
            let answer = erased(&l.host, "n-a").await?;
            assert_eq!(answer["gone"][0]["session"], "n-a", "{answer}");
        }
        assert!(!mentions(l.root(), SECRET)?);
        // Told by itself after the restart.
        let stop = stopped(&mut l.ws).await?;
        assert_eq!(stop["session_id"], "n-a");
        assert_eq!(history(&l.host, "n-b").await?["summary"]["drafts"], 1);
        l.host.stop().await?;
    }
    eprintln!("{whole} of 8 kills came before the commit");
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn work_that_is_open_keeps_a_session() -> Result<()> {
    let mut l = lab_with(600_000, false, true).await?;
    // A prompt waits behind a stopped turn.
    api(&l.host, &more("second")).await?;
    refused(&l.host, &change("trash", "away"), "a turn is running").await?;
    soon(
        &l.host,
        &json!({"tag":"stop","session":"n-a","operation":"halt","prompt":"first"}),
    )
    .await?;
    workers::next(&mut l.ws, "cancel_turn").await?;
    finish(&mut l).await?;
    rest(&mut l, 4).await?;
    let at = version(&l.host, "n-a").await?;
    at_last(&l.host, "n-a", "prompts are waiting").await?;
    let page = api_reading(
        &l.host,
        &json!({"tag":"history","session":"n-a"}),
        "trash_kept,trash_family",
    )
    .await?;
    assert!(
        page["summary"]["trash_kept_reason"]
            .as_str()
            .is_some_and(|reason| reason.contains("prompts"))
    );
    assert_eq!(page["summary"]["trash_kept"], true, "{page}");
    assert!(
        history(&l.host, "n-a").await?["summary"]
            .get("trash_kept")
            .is_none()
    );
    assert_eq!(page["summary"]["queued"], 1);
    // Without the prompt it can go.
    api(&l.host, &change("restore_shown", "back")).await?;
    api(
        &l.host,
        &json!({"tag":"withdraw","session":"n-a","operation":"take","prompt":"second"}),
    )
    .await?;
    soon(&l.host, &change("trash", "away-2")).await?;
    kept(&l.host, "n-a", &at, "as it was shown").await?;
    erased(&l.host, "n-a").await?;
    l.host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn an_unknown_outcome_keeps_a_session() -> Result<()> {
    let mut l = lab_with(600_000, false, true).await?;
    finish(&mut l).await?;
    soon(&l.host, &more("second")).await?;
    workers::next(&mut l.ws, "prompt").await?;
    // The Machine lost the worker before it said anything about the prompt.
    let mut lost = worker(&l.start, 4);
    lost["state"] = json!("exited");
    lost["exit_detail"] = json!("worker exited");
    again(&mut l, vec![lost]).await?;
    // Either answer keeps the session, as soon as the loss was processed.
    let mut away = None;
    for () in asking() {
        match api(&l.host, &change("trash", "away")).await {
            Ok(_) => away = Some(true),
            Err(e) if e.to_string().contains("unknown") => away = Some(false),
            Err(_) => tokio::time::sleep(Duration::from_millis(20)).await,
        }
        if away.is_some() {
            break;
        }
    }
    if away.context("no answer to the deletion")? {
        for _ in 0..20 {
            let at = version(&l.host, "n-a").await?;
            let answer = erase(&l.host, "n-a", &at).await?;
            assert_eq!(answer["gone"], json!([]), "{answer}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let at = version(&l.host, "n-a").await?;
        kept(&l.host, "n-a", &at, "outcome is unknown").await?;
    } else {
        refused(&l.host, &change("trash", "away"), "unknown").await?;
    }
    l.host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn the_waiting_time_is_one_choice_for_all_devices() -> Result<()> {
    let l = lab_with(600_000, false, true).await?;
    let (status, body) = l.host.request("/v1/trash", None, &person()).await?;
    assert_eq!(status, 200, "{body}");
    assert!(body.contains(r#""days":30"#), "{body}");
    let choose = |operation: &str, revision: u64, days: u64| json!({"tag":"keep_for","operation":operation,"revision":revision,"days":days});
    for (ask, status, days) in [
        (choose("one", 0, 7), 200, 7),
        (choose("one", 0, 7), 200, 7),
        (choose("two", 0, 14), 409, 7),
        (choose("two", 1, 0), 409, 7),
        (choose("two", 1, 366), 409, 7),
        (choose("two", 1, 365), 200, 365),
    ] {
        let answer = trash_api(&l.host, &ask).await?;
        assert_eq!(answer.0, status, "{ask} {}", answer.1);
        let (_, now) = l.host.request("/v1/trash", None, &person()).await?;
        let now: Value = serde_json::from_str(&now)?;
        assert_eq!(now["retention"]["days"], days);
    }
    l.host.stop().await
}

async fn stopped(ws: &mut Socket) -> Result<Value> {
    loop {
        let frame = read_any(ws).await?;
        if frame["frame"]["command"]["command"] == "stop_session" {
            return Ok(frame["frame"]["command"].clone());
        }
    }
}
async fn told(ws: &mut Socket) -> Result<Value> {
    loop {
        let frame = read_any(ws).await?;
        if frame["command"]["command"] == "adapter_request"
            || frame["command"]["command"] == "execution"
        {
            return Ok(frame["command"].clone());
        }
    }
}
async fn respond(ws: &mut Socket, ask: &Value, response: Value) -> Result<()> {
    let frame = json!({"type":"event","event":{"event":"adapter_response","request_id":ask["request_id"],"accepted":true,"payload":response}});
    ws.send(Message::Text(frame.to_string().into())).await?;
    Ok(())
}

async fn copy_of(host: &Process, ws: &mut Socket, s: &str) -> Result<Value> {
    soon(
        host,
        &json!({"tag":"fork","operation":format!("copy-{s}"),"session":s,"source":"n-a"}),
    )
    .await?;
    loop {
        let frame = read(ws).await?;
        if frame["command"]["command"] == "adapter_request" {
            return Ok(frame["command"]["request_id"].clone());
        }
    }
}

/// The checkout goes only with the Machine's word that it holds nothing
/// unsaved, and a copy keeps the part of the conversation it began with.
#[tokio::test]
#[ignore = "staged Pack"]
async fn a_copy_keeps_its_beginning_and_a_checkout_its_work() -> Result<()> {
    copy_keeps_its_beginning(false).await
}
/// The same where conversations can be handed to another service.
#[tokio::test]
#[ignore = "staged Pack"]
async fn a_copy_keeps_its_beginning_with_links_on() -> Result<()> {
    copy_keeps_its_beginning(true).await
}
async fn copy_keeps_its_beginning(link: bool) -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = projects::config(root.path())?;
    let mut cfg: Value = serde_json::from_slice(&fs::read(&path)?)?;
    cfg["account"]["policy"]["limits"]["sessions_at_once"] = json!(4);
    cfg["account"]["policy"]["first_start_ms"] = json!(1);
    for offer in ["fork", "trash", "delete_permanently"] {
        cfg[offer] = json!(true);
    }
    if link {
        cfg["link"] = json!({});
    }
    fs::write(&path, cfg.to_string())?;
    let mut host = Process::start(&path).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut ws = online(&host, &key, &enc).await?;
    api(&host, &projects::create("n-a")).await?;
    let id = projects::request(&mut ws, "n-a").await?;
    let prepared = json!({"type":"event","event":{"event":"adapter_response","request_id":id,"accepted":true,
        "payload":{"source_path":"/source","path":"/worktrees/n-a","created":true,"revision":"abc",
        "isolated":true,"checkout_proof":"creation-identity"}}});
    ws.send(Message::Text(prepared.to_string().into())).await?;
    let start = workers::next(&mut ws, "ensure_session").await?;
    let prompt = workers::ready(&mut ws, &start, "w").await?;
    let id = &prompt["command_id"];
    let answer = json!({"event":"update","update":{"sessionUpdate":"agent_message_chunk","messageId":"m","content":{"type":"text","text":"shown in the copy"}}});
    for (seq, body) in [
        (
            2,
            json!({"event":"agent_session_id","agent_session_id":"thread","materialized":true}),
        ),
        (
            3,
            json!({"event":"turn_started","command_id":id,"turn_id":id}),
        ),
        (4, answer),
        (
            5,
            json!({"event":"turn_ended","turn_id":id,"stop_reason":"EndTurn"}),
        ),
    ] {
        event(&mut ws, seq, body).await?;
    }
    let tree = copy_of(&host, &mut ws, "n-b").await?;
    event(&mut ws, 6, json!({"event":"error","message":SECRET})).await?;
    for seq in [7, 8] {
        event(&mut ws, seq, json!({"event":"update","update":{"sessionUpdate":"cowboy_subagent","sessionId":"helper","title":SECRET,"state":"completed"}})).await?;
    }
    assert!(remains(root.path())?.is_empty());
    soon(&host, &change("trash", "away")).await?;
    workers::next(&mut ws, "hibernate_session").await?;
    let mut rested = slept(&start, 8);
    rested["agent_session_id"] = json!("thread");
    send(&mut ws, json!({"type":"snapshot","worker":rested})).await?;
    at_last(&host, "n-a", "a copy of it has not started").await?;
    reply(&mut ws, tree, "/worktrees/n-b", true).await?;
    let copy = workers::next(&mut ws, "ensure_session").await?;
    let mut born = snapshot(&copy);
    born["launch"]
        .as_object_mut()
        .context("launch")?
        .remove("native_fork");
    born["last_runtime_seq"] = json!(0);
    send(&mut ws, json!({"type":"snapshot","worker":born})).await?;
    send(&mut ws, json!({"type":"worker_event","session_id":"n-b","worker_epoch":"w","runtime_seq":1,"event":{"event":"agent_session_id","agent_session_id":"copy","materialized":true}})).await?;
    send(&mut ws, json!({"type":"worker_event","session_id":"n-b","worker_epoch":"w","runtime_seq":2,"event":{"event":"status","state":"running"}})).await?;
    let gone = erased(&host, "n-a").await?;
    assert_eq!(gone["gone"], json!([{"session":"n-a","archived":true}]));
    assert!(!mentions(root.path(), SECRET)?);
    // The provider still has both. Where they are is known, and no word of them.
    let left = remains(root.path())?;
    assert_eq!(
        left.iter()
            .map(|r| (r["conversation"].as_str(), r["kind"].as_str()))
            .collect::<Vec<_>>(),
        [
            (Some("helper"), Some("helper")),
            (Some("thread"), Some("own"))
        ]
    );
    for row in &left {
        let mut row = row.clone();
        let fields = row.as_object_mut().context("row")?;
        ensure!(fields.remove("at").is_some_and(|at| at.as_u64() > Some(0)));
        fields.retain(|name, _| name != "conversation" && name != "kind");
        assert_eq!(
            row,
            json!({"provider":start["session"]["provider"],"machine":"fixture","account":"fixture",
                "account_id":start["session"]["provider_account_id"],"session":"n-a"})
        );
    }
    let read_source = |host: &Process| {
        let ask = json!({"session":"n-a","limit":50}).to_string();
        let headers = person();
        let addr = host.addr;
        async move {
            let host = addr;
            let mut stream = TcpStream::connect(host).await?;
            let request = format!(
                "POST /v1/transcript HTTP/1.1\r\nHost: {NAME}\r\n{headers}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{ask}",
                ask.len()
            );
            stream.write_all(request.as_bytes()).await?;
            let mut text = String::new();
            stream.read_to_string(&mut text).await?;
            Ok::<_, anyhow::Error>(text)
        }
    };
    let text = read_source(&host).await?;
    assert!(
        text.starts_with("HTTP/1.1 200") && text.contains("shown in the copy"),
        "{text}"
    );
    assert!(text.contains(r#""last":5"#), "{text}");

    // A linked copy forbids even asking for removal, including after restart.
    let stop = stopped(&mut ws).await?;
    assert_eq!(stop["session_id"], "n-a");
    send(&mut ws, json!({"type":"command_ack","command_id":stop["command_id"],"session_id":"n-a","accepted":true})).await?;
    assert!(
        timeout(Duration::from_secs(4), told(&mut ws))
            .await
            .is_err()
    );
    let (status, report) = host.request("/v1/trash/checkouts", None, &person()).await?;
    assert_eq!(status, 200);
    assert!(report.contains("linked copy"), "{report}");
    host.child.kill().await?;
    host = Process::start(&path).await?;
    born["agent_session_id"] = json!("copy");
    born["last_runtime_seq"] = json!(2);
    ws = line(&host, &key, &enc, vec![born]).await?;
    // After a restart it is asked again. A stranger's checkout is not removed.
    let stop = stopped(&mut ws).await?;
    send(&mut ws, json!({"type":"command_ack","command_id":stop["command_id"],"session_id":"n-a","accepted":true})).await?;
    assert!(
        timeout(Duration::from_secs(4), told(&mut ws))
            .await
            .is_err()
    );
    assert_eq!(rows(root.path())?["service_deletions"].len(), 1);
    assert!(read_source(&host).await?.contains("shown in the copy"));

    // With the last copy its beginning goes too.
    soon(
        &host,
        &json!({"tag":"trash","session":"n-b","operation":"away-b"}),
    )
    .await?;
    workers::next(&mut ws, "hibernate_session").await?;
    let mut done = slept(&copy, 2);
    done["agent_session_id"] = json!("copy");
    done["launch"]
        .as_object_mut()
        .context("launch")?
        .remove("native_fork");
    send(&mut ws, json!({"type":"snapshot","worker":done})).await?;
    erased(&host, "n-b").await?;
    // The copy names what it was made from, which it can still need there.
    let now = remains(root.path())?;
    assert_eq!(now[..2], left[..]);
    assert_eq!(now.len(), 3);
    assert_eq!(now[2]["conversation"], "copy");
    assert_eq!(now[2]["base"], "thread");
    assert!(!mentions(root.path(), "shown in the copy")?);
    assert!(read_source(&host).await?.starts_with("HTTP/1.1 409"));
    // Only the original proven workspace is eligible. The other Machine
    // response carried no identity. A lost reply is checked again on restart.
    let ask = told(&mut ws).await?;
    assert_eq!(
        ask["payload"],
        json!({"retire":"n-a","project":"/source","checkout":"/worktrees/n-a","proof":"creation-identity"})
    );
    host.child.kill().await?;
    host = Process::start(&path).await?;
    ws = line(&host, &key, &enc, vec![]).await?;
    let stop = stopped(&mut ws).await?;
    assert_eq!(stop["session_id"], "n-a");
    send(&mut ws,json!({"type":"command_ack","command_id":stop["command_id"],"session_id":"n-a","accepted":true})).await?;
    let again = told(&mut ws).await?;
    assert_eq!(again["payload"], ask["payload"]);
    assert_ne!(again["request_id"], ask["request_id"]);
    respond(&mut ws, &ask, json!({"retire":"n-a","outcome":"absent"})).await?;
    if link {
        respond(&mut ws, &again, json!({"retire":"n-b","outcome":"absent"})).await?;
        assert!(
            timeout(Duration::from_secs(4), told(&mut ws))
                .await
                .is_err()
        );
        assert_eq!(rows(root.path())?["service_deletions"].len(), 2);
    } else {
        respond(&mut ws, &again, json!({"retire":"n-a","outcome":"absent"})).await?;
        wait_for(root.path(), "service_deletions", 1).await?;
        assert!(!naming(root.path(), "n-a")?.contains(&"service_checkout_cleanup".to_owned()));
    }
    host.stop().await
}

async fn library(host: &Process, path: &str, body: Option<Value>) -> Result<(u16, Value)> {
    let binding = format!("{:x}", Sha256::digest("matrix.gui.off:person"));
    let (status, text) = host
        .request(
            &format!("/v1/drafts/library{path}"),
            body.map(|v| v.to_string()).as_deref(),
            &format!("{}Matrix-Library: {binding}\r\n", person()),
        )
        .await?;
    Ok((status, serde_json::from_str(&text)?))
}
async fn folders(host: &Process, change: Option<(&str, Value)>) -> Result<Value> {
    let body = change.map(|(id, change)| json!({"operation":id,"change":change}).to_string());
    let (status, text) = host
        .request("/v1/folders", body.as_deref(), &person())
        .await?;
    ensure!(status == 200, "{status} {text}");
    Ok(serde_json::from_str(&text)?)
}
/// One folder in Trash with a session and two drafts, and one draft beside it.
async fn filed() -> Result<(Lab, Value)> {
    let mut l = shelf().await?;
    l.host.child.kill().await?;
    let mut cfg: Value = serde_json::from_slice(&fs::read(&l.cfg)?)?;
    for offer in [
        "folder_trash",
        "draft_library",
        "trash",
        "delete_permanently",
        "empty_trash",
    ] {
        cfg[offer] = json!(true);
    }
    fs::write(&l.cfg, cfg.to_string())?;
    let alive = vec![worker(&l.start, 4)];
    again(&mut l, alive).await?;
    let make = json!({"tag":"create","id":"f1","name":"Work"});
    folders(&l.host, Some(("make", make))).await?;
    let put = json!({"tag":"file","sessions":["n-a"],"folder":"f1"});
    let revision = folders(&l.host, Some(("put", put))).await?["revision"].clone();
    for (id, parent) in [
        ("one", json!("f1")),
        ("two", json!("f1")),
        ("else", Value::Null),
    ] {
        let change = json!({"type":"create","kind":"document","title":id,"body":format!("text of {id}"),"parent_id":parent,"attachments":[]});
        let (status, said) = library(&l.host, "/mutations", Some(json!({"document_id":id,"operation_id":format!("c-{id}"),"expected_revision":0,"change":change}))).await?;
        ensure!(status == 200, "{status} {said}");
    }
    let away = json!({"tag":"folder_trash","id":"f1","revision":revision});
    let shown = folders(&l.host, Some(("away", away))).await?;
    workers::next(&mut l.ws, "hibernate_session").await?;
    send(
        &mut l.ws,
        json!({"type":"snapshot","worker":slept(&l.start,4)}),
    )
    .await?;
    Ok((l, shown))
}
fn note(id: &str, revision: u64, at: &Value) -> Value {
    json!({"targets":[{"id":id,"expected_revision":revision,"expected_trashed_at_ms":at}]})
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn a_draft_goes_out_of_its_folder_in_trash() -> Result<()> {
    let (l, shown) = filed().await?;
    let at = &shown["folders"][0]["trashed_ms"];
    for wrong in [
        note("one", 2, at),
        note("one", 1, &json!(at.as_u64().context("time")? + 1)),
        note("else", 1, at),
    ] {
        assert_eq!(library(&l.host, "/purge", Some(wrong)).await?.0, 409);
    }
    assert_eq!(
        library(&l.host, "/purge", Some(note("one", 1, at)))
            .await?
            .0,
        200
    );
    let left = library(&l.host, "", None).await?.1;
    assert_eq!(left["entries"].as_array().map(Vec::len), Some(2), "{left}");
    // Out of Trash again it is a live draft.
    let back = json!({"tag":"folder_restore","id":"f1","revision":shown["revision"]});
    folders(&l.host, Some(("back", back))).await?;
    assert_eq!(
        library(&l.host, "/purge", Some(note("two", 1, at)))
            .await?
            .0,
        409
    );
    l.host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn a_session_goes_out_of_its_folder_in_trash() -> Result<()> {
    let (l, _) = filed().await?;
    confirmed_sleep(l.root()).await?;
    assert_eq!(erased(&l.host, "n-a").await?["gone"][0]["session"], "n-a");
    let now = folders(&l.host, None).await?;
    assert_eq!(now["places"], json!([]));
    assert!(now["folders"][0]["trashed_ms"].is_number(), "{now}");
    l.host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn a_folder_goes_with_its_session_and_its_drafts() -> Result<()> {
    let (mut l, shown) = filed().await?;
    confirmed_sleep(l.root()).await?;
    let row = &shown["folders"][0];
    let at = &row["trashed_ms"];
    let seen = version(&l.host, "n-a").await?;
    let whole = |operation: &str, revision: &Value, drafts: &[&str]| {
        let mut ask = plan(operation, "n-a", &seen);
        ask["folders"] = json!({"revision":revision,"items":[{"id":"f1","batch":row["trash_batch"],"trashed_ms":at}]});
        ask["drafts"] = drafts
            .iter()
            .map(|id| json!({"id":id,"revision":1,"trashed_ms":at}))
            .collect();
        ask
    };
    let now = folders(&l.host, None).await?["revision"].clone();
    let good = whole("good", &now, &["one", "two"]);
    let token = admin(&l.cfg, "issue", "session", "n-a").await?;
    let (status, _) = l
        .host
        .request(
            "/v1/trash",
            Some(&good.to_string()),
            &format!("Authorization: Bearer {token}\r\n"),
        )
        .await?;
    assert_eq!(status, 403);
    let before = rows(l.root())?;
    for short in [
        whole("short", &now, &["one"]),
        whole("other", &now, &["one", "two", "else"]),
        whole("stale", &json!(0), &["one", "two"]),
    ] {
        assert_eq!(trash_api(&l.host, &short).await?.0, 409);
    }
    assert_eq!(
        rows(l.root())?["library_documents"],
        before["library_documents"]
    );
    let (status, said) = trash_api(&l.host, &good).await?;
    assert!(status == 200 && said["done"] == true, "{status} {said}");
    assert_eq!(folders(&l.host, None).await?["folders"], json!([]));
    let left = library(&l.host, "", None).await?.1;
    assert_eq!(left["entries"][0]["id"], "else");
    assert_eq!(left["entries"].as_array().map(Vec::len), Some(1));
    // The receipt says the same after a restart, and nothing goes twice.
    l.host.child.kill().await?;
    again(&mut l, vec![]).await?;
    assert_eq!(trash_api(&l.host, &good).await?.1, said);
    l.host.stop().await
}

#[tokio::test]
#[ignore = "staged service"]
async fn managed_picture_cleanup_survives_restart_and_requires_its_own_ack() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = projects::config(root.path())?;
    let mut cfg: Value = serde_json::from_slice(&fs::read(&path)?)?;
    cfg["trash"] = json!(true);
    cfg["delete_permanently"] = json!(true);
    fs::write(&path, cfg.to_string())?;
    let mut host = Process::start(&path).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    host.child.kill().await?;
    // A stopped disposable ledger after purging a conversation. The worker
    // has already gone. Only its managed directory remains on the Machine.
    let id = format!("n-c-{}", "a".repeat(64));
    {
        let db = rusqlite::Connection::open(root.path().join("ledger/ledger.sqlite"))?;
        db.execute_batch(include_str!(
            "../../../service-core/src/join/image_cleanup.sql"
        ))?;
        db.execute(
            "INSERT INTO service_image_cleanup VALUES(?,'fixture',NULL,1)",
            [&id],
        )?;
    }
    host = Process::start(&path).await?;
    let mut ws = online(&host, &key, &enc).await?;
    let ask = told(&mut ws).await?;
    assert_eq!(
        ask["request"]["action"],
        json!({"kind":"close_managed_child","child_session_id":id})
    );
    host.child.kill().await?;
    host = Process::start(&path).await?;
    ws = online(&host, &key, &enc).await?;
    let again = told(&mut ws).await?;
    assert_eq!(ask["request"], again["request"]);
    assert_ne!(ask["request_id"], again["request_id"]);
    let closed = |cmd: &Value| json!({"type":"event","event":{"event":"execution_response","request_id":cmd["request_id"],"response":{"kind":"closed"}}});
    ws.send(Message::Text(closed(&ask).to_string().into()))
        .await?;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(rows(root.path())?["service_image_cleanup"].len(), 1);
    ws.send(Message::Text(closed(&again).to_string().into()))
        .await?;
    wait_for(root.path(), "service_image_cleanup", 0).await?;
    host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn deleted_checkout_reply_does_not_break_another_creation() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = projects::config(root.path())?;
    let mut cfg: Value = serde_json::from_slice(&fs::read(&path)?)?;
    cfg["trash"] = json!(true);
    cfg["delete_permanently"] = json!(true);
    fs::write(&path, cfg.to_string())?;
    let host = Process::start(&path).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut ws = online(&host, &key, &enc).await?;
    let mut empty = projects::create("n-a");
    empty.as_object_mut().unwrap().remove("first");
    api(&host, &empty).await?;
    let late = projects::request(&mut ws, "n-a").await?;
    api(&host, &projects::create("n-b")).await?;
    let active = projects::request(&mut ws, "n-b").await?;
    soon(&host, &change("trash", "away")).await?;
    assert_eq!(erased(&host, "n-a").await?["gone"][0]["session"], "n-a");
    reply(&mut ws, late, "/worktrees/n-a", true).await?;
    reply(&mut ws, active, "/worktrees/n-b", true).await?;
    let start = workers::next(&mut ws, "ensure_session").await?;
    assert_eq!(start["session"]["cwd"], "/worktrees/n-b");
    host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn steer_survives_another_sessions_late_checkout() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = projects::config(root.path())?;
    let mut cfg: Value = serde_json::from_slice(&fs::read(&path)?)?;
    for key in ["trash", "delete_permanently", "steer", "delivery_steer"] {
        cfg[key] = json!(true);
    }
    cfg["account"]["policy"]["limits"]["sessions_at_once"] = json!(4);
    fs::write(&path, cfg.to_string())?;
    let host = Process::start(&path).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut ws = online(&host, &key, &enc).await?;
    api(&host, &projects::create("n-a")).await?;
    let prep = projects::request(&mut ws, "n-a").await?;
    reply(&mut ws, prep, "/worktrees/n-a", true).await?;
    let start = workers::next(&mut ws, "ensure_session").await?;
    let prompt = workers::ready(&mut ws, &start, "w").await?;
    let id = &prompt["command_id"];
    event(
        &mut ws,
        2,
        json!({"event":"agent_session_id","agent_session_id":"thread","materialized":true}),
    )
    .await?;
    event(
        &mut ws,
        3,
        json!({"event":"turn_started","command_id":id,"turn_id":id}),
    )
    .await?;
    api(&host,&json!({"tag":"create","provider":"codex","session":"n-gone","project":"demo","operation":"create-gone"})).await?;
    let late = awaited(async {
        loop {
            let cmd = read(&mut ws).await?["command"].clone();
            if cmd["adapter"] == "workspace" && cmd["payload"]["session_id"] == "n-gone" {
                return Ok::<_, anyhow::Error>(cmd["request_id"].clone());
            }
        }
    })
    .await?;
    soon(
        &host,
        &json!({"tag":"trash","session":"n-gone","operation":"away"}),
    )
    .await?;
    assert_eq!(
        erased(&host, "n-gone").await?["gone"][0]["session"],
        "n-gone"
    );
    let page = api_reading(&host, &json!({"tag":"history","session":"n-a"}), "delivery").await?;
    let target = &page["summary"]["steer"];
    assert_eq!(target["target"]["turn_id"], *id);
    reply(&mut ws, late, "/worktrees/n-gone", true).await?;
    // Wait for the preceding inbound frame to be consumed. The control
    // response cannot overtake it on the same WebSocket.
    ws.send(Message::Ping(b"checkout".to_vec().into())).await?;
    awaited(async {
        loop {
            match ws.next().await.context("checkout closed the line")?? {
                Message::Pong(bytes) if bytes.as_ref() == b"checkout" => {
                    return Ok::<_, anyhow::Error>(());
                }
                _ => {}
            }
        }
    })
    .await?;
    let ask = json!({"tag":"steer","operation":"move","session":"n-a","text":"more","prompt":target["prompt"],"target":target["target"]});
    assert_eq!(api(&host, &ask).await?["tag"], "accepted");
    let sent = awaited(workers::next(&mut ws, "steer")).await?;
    assert_eq!(sent["turn_id"], *id);
    host.stop().await
}

#[path = "way_back.rs"]
mod way_back;
