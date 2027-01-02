//! Two nodes and the main behind them. A page sees the same on each, never an
//! older state than it saw before, and can read on while the main is away.
use super::{
    super::{node, stand},
    *,
};
use tokio::sync::watch;

struct Reply {
    status: u16,
    head: String,
    body: Value,
}

impl Reply {
    fn number(&self, name: &str) -> Option<u64> {
        let mut lines = self.head.lines().filter_map(|line| line.split_once(": "));
        lines.find(|(key, _)| *key == name)?.1.parse().ok()
    }
}

/// As the page of a person asks, with the highest number that it saw.
async fn ask(at: &stand::Address, path: &str, body: &Value, seen: u64) -> Result<Reply> {
    ask_as("synthetic", at, path, body, seen).await
}

/// The same from the browser with this session, or from one without any.
async fn ask_as(
    browser: &str,
    at: &stand::Address,
    path: &str,
    body: &Value,
    seen: u64,
) -> Result<Reply> {
    let cookie = match browser {
        "" => String::new(),
        session => format!("Cookie: __Host-session={session}\r\n"),
    };
    let (method, body) = match body {
        Value::Null => ("GET", String::new()),
        body => ("POST", body.to_string()),
    };
    let mut stream = at.connect().await?;
    let text = format!(
        "{method} {path} HTTP/1.1\r\nHost: {NAME}\r\nOrigin: https://{NAME}\r\n{cookie}matrix-seen: {seen}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(text.as_bytes()).await?;
    let mut text = String::new();
    awaited(stream.read_to_string(&mut text)).await?;
    let (head, body) = text.split_once("\r\n\r\n").context("HTTP")?;
    Ok(Reply {
        status: head[9..12].parse()?,
        head: head.to_lowercase(),
        body: serde_json::from_str(body).unwrap_or(Value::Null),
    })
}

/// The line from the nodes to the main. What is on its way ends with a change.
enum Line {
    To(stand::Address),
    Slow,
    Cut,
}

fn line(main: &Process) -> Result<watch::Sender<Line>> {
    let world = net::sim::world()?;
    let (line, state) = watch::channel(Line::To(main.address()));
    tokio::spawn(async move {
        while let Ok((mut from, _)) = world.accept().await {
            let mut state = state.clone();
            tokio::spawn(async move {
                let to = loop {
                    match &*state.borrow_and_update() {
                        Line::To(main) => break main.clone(),
                        Line::Cut => return,
                        Line::Slow => {}
                    }
                    if state.changed().await.is_err() {
                        return;
                    }
                };
                let Ok(mut to) = to.connect().await else {
                    return;
                };
                tokio::select! {
                    _ = state.changed() => {}
                    _ = tokio::io::copy_bidirectional(&mut from, &mut to) => {}
                }
            });
        }
    });
    Ok(line)
}

/// Only the number of the state differs, which is taken at each reading.
fn same(mut value: Value) -> Value {
    fn drop_order(value: &mut Value) {
        match value {
            Value::Object(all) => {
                all.remove("order");
                all.values_mut().for_each(drop_order);
            }
            Value::Array(all) => all.iter_mut().for_each(drop_order),
            _ => {}
        }
    }
    drop_order(&mut value);
    value
}

#[tasks::test]
#[ignore = "requires the staged session Pack"]
async fn pages_read_from_nodes_as_from_the_main() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = prepare(root.path())?;
    node::allow(&cfg)?;
    let mut settings: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    settings["folders"] = json!(true);
    fs::write(&cfg, settings.to_string())?;
    let main = Process::start(&cfg).await?;
    settings["link"] = json!({});
    fs::write(&cfg, settings.to_string())?;
    let (key, encryption) = enroll(&main, root.path()).await?;
    let mut ws = online(&main, &key, &encryption).await?;
    let store = Store::default();
    let mut fake = Machine::new(&store, None);
    let create = json!({"tag":"create","session":"n-a","operation":"one","provider":"codex","first":"first text"});
    api(&main, &create).await?;
    let start = command(&mut ws, &store, &mut fake, "ensure_session").await?;
    send(
        &mut ws,
        json!({"type":"snapshot","worker":snapshot(&start)}),
    )
    .await?;
    event(&mut ws, 1, json!({"event":"ready"})).await?;
    let prompt = command(&mut ws, &store, &mut fake, "prompt").await?;
    let id = &prompt["command_id"];
    for (seq, body) in [
        (
            2,
            json!({"event":"turn_started","turn_id":id,"command_id":id}),
        ),
        (
            3,
            json!({"event":"update","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"the answer"}}}),
        ),
        (
            4,
            json!({"event":"turn_ended","turn_id":id,"stop_reason":"EndTurn"}),
        ),
    ] {
        event(&mut ws, seq, body).await?;
    }
    loop {
        let msg = read(&mut ws).await?;
        if msg["frame"]["type"] == "ack" && msg["frame"]["runtime_seq"] == 4 {
            break;
        }
    }

    let line = line(&main)?;
    let one = node::Node::start(&cfg, main.addr, "one").await?;
    let two = node::Node::start(&cfg, main.addr, "two").await?;
    let history = json!({"tag":"history","session":"n-a"});
    let reads = [
        (service::PATH, json!({"tag":"list"})),
        (service::PATH, history.clone()),
        ("/v1/transcript", json!({"session":"n-a"})),
    ];
    let told = ask(&main.address(), service::PATH, &history, 0).await?;
    let mut seen = told.number("matrix-seen").context("no number")?;
    for (path, body) in &reads {
        let want = ask(&main.address(), path, body, 0).await?;
        assert_eq!(want.status, 200, "{body}");
        assert_eq!(
            want.number("matrix-age"),
            None,
            "the main has the state of now"
        );
        for node in [&one, &two] {
            let got = ask(&node.address(), path, body, seen).await?;
            assert_eq!(got.status, 200, "{body}");
            assert!(
                got.number("matrix-age").is_some(),
                "not from the copy: {body}"
            );
            assert_eq!(same(got.body), same(want.body.clone()), "{body}");
        }
    }

    // A change goes through one node. The page then moves to the other one.
    let has = |page: &Value, operation: &str| page["items"].to_string().contains(operation);
    for (n, (by, next)) in [(&one, &two), (&two, &one)].into_iter().enumerate() {
        let operation = format!("later-{n}");
        let prompt = json!({"tag":"prompt","session":"n-a","operation":operation,"text":format!("text {n}")});
        let done = ask(&by.address(), service::PATH, &prompt, seen).await?;
        assert_eq!(done.status, 200, "{}", done.body);
        for node in [by, next] {
            let page = ask(&node.address(), service::PATH, &history, seen).await?;
            seen = seen.max(page.number("matrix-seen").context("no number")?);
            assert!(has(&page.body, &operation), "an older state: {}", page.body);
        }
    }

    // A folder is made at the main itself, and then the main is slow. The list
    // from before is without it and must not be shown.
    let folders = "/v1/folders";
    let first = ask(&one.address(), folders, &Value::Null, seen).await?;
    assert_eq!(first.status, 200, "{}", first.body);
    let made = json!({"operation":"f-a","change":{"tag":"create","id":"f-a","name":"own folder"}});
    let made = ask(&main.address(), folders, &made, seen).await?;
    assert_eq!(made.status, 200, "{}", made.body);
    seen = seen.max(made.number("matrix-seen").context("no number")?);
    line.send_replace(Line::Slow);
    let at = one.address();
    let (slow, ()) = tokio::join!(ask(&at, folders, &Value::Null, seen), async {
        clock::sleep(Duration::from_millis(1500)).await;
        line.send_replace(Line::To(main.address()));
    });
    assert!(slow?.body.to_string().contains("own folder"));

    // Without the main everything that was here can be read, and nothing is accepted.
    awaited(async {
        while ask(&one.address(), service::PATH, &history, 0)
            .await?
            .number("matrix-seen")
            < Some(seen)
        {
            clock::sleep(Duration::from_millis(20)).await;
        }
        anyhow::Ok(())
    })
    .await?;
    let lost = json!({"tag":"prompt","session":"n-a","operation":"lost","text":"last text"});
    drop(ws);
    line.send_replace(Line::Cut);
    main.stop().await?;
    for (path, body) in &reads {
        let got = ask(&one.address(), path, body, seen).await?;
        assert_eq!(got.status, 200, "{body}");
        assert!(got.number("matrix-age").is_some(), "{body}");
    }
    assert_eq!(
        ask(&one.address(), service::PATH, &lost, seen)
            .await?
            .status,
        502
    );

    // The main began anew, and the nodes go on by themselves.
    let main = Process::start(&cfg).await?;
    line.send_replace(Line::To(main.address()));
    api(&main, &lost).await?;
    for node in [&one, &two] {
        awaited(async {
            loop {
                let page = ask(&node.address(), service::PATH, &history, seen).await?;
                if has(&page.body, "lost") && page.number("matrix-age").is_some() {
                    return anyhow::Ok(());
                }
                clock::sleep(Duration::from_millis(50)).await;
            }
        })
        .await?;
    }

    // A node that the main refuses reads nothing from its copy any more. Its
    // pages go on over the main and are not signed out by that.
    let mut watch = one.address().connect().await?;
    let text = format!(
        "POST /v1/watch HTTP/1.1\r\nHost: {NAME}\r\nOrigin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"
    );
    watch.write_all(text.as_bytes()).await?;
    let mut text = [0; 12];
    awaited(watch.read_exact(&mut text)).await?;
    assert_eq!(&text, b"HTTP/1.1 200");
    admin(&cfg, "revoke", "node", "one").await?;
    // Its stream ends, so that the page opens one at the main.
    awaited(watch.read_to_end(&mut Vec::new())).await?;
    awaited(async {
        loop {
            let page = ask(&one.address(), service::PATH, &history, seen).await?;
            assert_eq!(page.status, 200, "{}", page.body);
            if page.number("matrix-age").is_none() && one.health().await?["copy"] == false {
                return anyhow::Ok(());
            }
            clock::sleep(Duration::from_millis(50)).await;
        }
    })
    .await?;
    assert!(
        ask(&two.address(), service::PATH, &history, seen)
            .await?
            .number("matrix-age")
            .is_some()
    );
    // It does not forget that when it starts without the main.
    let addr = main.addr;
    line.send_replace(Line::Cut);
    main.stop().await?;
    one.kill().await?;
    let one = node::Node::begin(&cfg, addr, "one").await?;
    awaited(async {
        while one.health().await?["age_ms"].is_null() {
            clock::sleep(Duration::from_millis(20)).await;
        }
        anyhow::Ok(())
    })
    .await?;
    assert_eq!(one.health().await?["copy"], false);
    assert_eq!(
        ask(&one.address(), service::PATH, &history, 0)
            .await?
            .status,
        502
    );
    Ok(())
}

/// A node asks the main by itself whether both say the same. When not, it gives
/// nothing from its copy until they do again, and says so.
#[tasks::test]
#[ignore = "requires the staged session Pack"]
async fn a_node_that_differs_stops_by_itself() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = prepare(root.path())?;
    node::allow(&cfg)?;
    let main = Process::start(&cfg).await?;
    let (key, encryption) = enroll(&main, root.path()).await?;
    let _ws = online(&main, &key, &encryption).await?;
    for n in 0..3 {
        api(&main, &json!({"tag":"create","session":format!("n-{n}"),"operation":"one","provider":"codex","first":"first text"})).await?;
    }
    let _line = line(&main)?;
    let node = node::Node::start(&cfg, main.addr, "shadow").await?;
    let until = async |what: &'static str, is: &dyn Fn(&Value) -> bool| -> Result<Value> {
        // Longer than the last of several looks at one answer.
        let found = clock::timeout(Duration::from_secs(900), async {
            loop {
                let health = node.health().await?;
                if is(&health) {
                    return anyhow::Ok(health);
                }
                clock::sleep(Duration::from_millis(50)).await;
            }
        });
        match found.await {
            Ok(health) => health,
            Err(_) => anyhow::bail!("{what}: {}", node.health().await?),
        }
    };
    let all = until("the same", &|h| {
        h["checked"]["same"].as_u64() >= Some(20) && h["checked"]["pages"] == 1
    })
    .await?;
    assert_eq!(
        (&all["checked"]["differs"], &all["checked"]["pages_differ"]),
        (&json!(0), &json!(0)),
        "{all}"
    );
    assert_eq!(all["copy"], true);

    // Something else writes the ledger of the main. The node compares, and then
    // has that too.
    let settings: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    let file = Path::new(settings["ledger"].as_str().context("ledger")?).join("ledger.sqlite");
    let silent = "CREATE TABLE silent(a)";
    rusqlite::Connection::open(file)?.execute_batch(silent)?;
    let own = root.path().join("shadow/ledger");
    let copy = own.join("ledger.sqlite");
    let has = || {
        rusqlite::Connection::open(&copy)
            .is_ok_and(|db| db.table_exists(None, "silent").unwrap_or(false))
    };
    until("compared", &|h| h["copy"] == true && has()).await?;

    // A row that did not come from the main, after the last one that did.
    clock::sleep(Duration::from_secs(120)).await;
    let rows = rusqlite::Connection::open(own.join("node.sqlite"))?;
    let change = |from: &str, to: &str| {
        rows.execute(
            "UPDATE facts SET value=CAST(replace(CAST(value AS TEXT),?,?) AS BLOB) WHERE key='s/n-1'",
            (from, to),
        )
    };
    let (is, wrong) = (r#""queued":1"#, r#""queued":7"#);
    let row = || {
        rows.query_row(
            "SELECT CAST(value AS TEXT) FROM facts WHERE key='s/n-1'",
            [],
            |r| r.get::<_, String>(0),
        )
    };
    assert!(row()?.contains(is), "{}", row()?);
    change(is, wrong)?;
    until("stopped", &|h| {
        h["copy"] == false && h["checked"]["differs"] == 1
    })
    .await?;
    let list = ask(&node.address(), service::PATH, &json!({"tag":"list"}), 0).await?;
    assert!(list.number("matrix-age").is_none(), "from the copy");
    assert!(!list.body.to_string().contains(wrong), "{}", list.body);
    change(wrong, is)?;
    until("serves again", &|h| h["copy"] == true).await?;
    Ok(())
}

/// A node gives nothing to who is not signed in, whether its line stands or not.
/// It hears of a sign-out at once, and without its main it stops soon.
#[tasks::test]
#[ignore = "requires the staged session Pack"]
async fn a_node_gives_nothing_without_a_session() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = prepare(root.path())?;
    node::allow(&cfg)?;
    let mut settings: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    settings["folders"] = json!(true);
    settings["signin"]["session_seconds"] = json!(43200);
    fs::write(&cfg, settings.to_string())?;
    let persons =
        Path::new(settings["signin"]["state_dir"].as_str().context("state")?).join("persons");
    let name = |browser: &str| {
        use sha2::{Digest, Sha256};
        persons.join(format!("{:x}", Sha256::digest(browser.as_bytes())))
    };
    let main = Process::start(&cfg).await?;
    let (key, encryption) = enroll(&main, root.path()).await?;
    let _ws = online(&main, &key, &encryption).await?;
    api(&main, &json!({"tag":"create","session":"n-a","operation":"one","provider":"codex","first":"first text"})).await?;
    let mut grant: Value = serde_json::from_slice(&fs::read(name("synthetic"))?)?;
    let now = clock::wall().duration_since(std::time::UNIX_EPOCH)?;
    grant["expires"] = json!(now.as_secs() + 7200);
    for browser in ["synthetic", "leaves"] {
        fs::write(name(browser), grant.to_string())?;
    }
    grant["expires"] = json!(1);
    fs::write(name("expired"), grant.to_string())?;
    let line = line(&main)?;
    let node = node::Node::start(&cfg, main.addr, "one").await?;
    let at = node.address();
    let one = json!({"session":"n-a"});
    let of = |tag: &str| json!({"tag":tag,"session":"n-a"});
    let own = [
        (service::PATH, json!({"tag":"list"})),
        (service::PATH, of("history")),
        ("/v1/transcript", one.clone()),
    ];
    let others = [
        (service::PATH, of("drafts")),
        (
            "/v1/transcript/search",
            json!({"session":"n-a","text":"first"}),
        ),
        ("/v1/transcript/follow", one),
        ("/v1/watch", json!({})),
        ("/v1/me", Value::Null),
        ("/v1/uploads/n-a", Value::Null),
        // These are kept from an earlier answer of the main.
        ("/v1/folders", Value::Null),
        ("/v1/projects", Value::Null),
    ];
    let refused = async |browsers: &[&str], what: &str| -> Result<()> {
        for browser in browsers {
            for (path, body) in own.iter().chain(&others) {
                let got = ask_as(browser, &at, path, body, 0).await?;
                let text = format!("{what}, {browser}, {path}: {} {}", got.status, got.body);
                // Without its line it asks nobody else.
                assert!(matches!(got.status, 401 | 502), "{text}");
                assert!(got.number("matrix-age").is_none(), "{text}");
                assert!(!got.body.to_string().contains("first text"), "{text}");
            }
        }
        Ok(())
    };
    let reads = async |browser: &str| -> Result<bool> {
        let mut all = true;
        for (path, body) in &own {
            let got = ask_as(browser, &at, path, body, 0).await?;
            all &= got.status == 200 && got.number("matrix-age").is_some();
        }
        Ok(all)
    };
    for kept in ["/v1/folders", "/v1/projects"] {
        assert_eq!(ask(&at, kept, &Value::Null, 0).await?.status, 200);
    }
    awaited(async {
        while !(reads("synthetic").await? && reads("leaves").await?) {
            clock::sleep(Duration::from_millis(50)).await;
        }
        anyhow::Ok(())
    })
    .await?;
    refused(&["", "broken", "expired"], "the line stands").await?;

    // At the main itself, as from another way.
    let out = ask_as("leaves", &main.address(), "/auth/sign-out", &json!({}), 0).await?;
    assert!(out.status < 400, "{}", out.status);
    let since = clock::wall();
    while reads("leaves").await? {
        clock::sleep(Duration::from_millis(50)).await;
    }
    let took = clock::wall().duration_since(since)?;
    assert!(took < Duration::from_secs(3), "{took:?}");
    eprintln!("a sign-out was heard after {took:?}");
    refused(&["leaves"], "signed out").await?;
    assert!(reads("synthetic").await?);

    line.send_replace(Line::Cut);
    let cut = clock::wall();
    refused(&["", "broken", "expired", "leaves"], "the line is cut").await?;
    clock::sleep(Duration::from_secs(59 * 60).saturating_sub(clock::wall().duration_since(cut)?))
        .await;
    assert!(reads("synthetic").await?, "a cut of 59 minutes");
    let mut open = at.connect().await?;
    let watch = format!(
        "POST /v1/watch HTTP/1.1\r\nHost: {NAME}\r\nOrigin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"
    );
    open.write_all(watch.as_bytes()).await?;
    let mut first = [0; 12];
    open.read_exact(&mut first).await?;
    assert_eq!(&first, b"HTTP/1.1 200");
    let mut rest = Vec::new();
    clock::timeout(Duration::from_secs(2 * 60), open.read_to_end(&mut rest))
        .await
        .context("an open stream goes on")??;
    let after = clock::wall().duration_since(cut)?;
    assert!(after > Duration::from_secs(60 * 60), "{after:?}");
    eprintln!("an open stream ended {after:?} after the cut");
    refused(&["synthetic", "leaves", ""], "cut for an hour").await?;
    assert_eq!(node.health().await?["copy"], false);
    line.send_replace(Line::To(main.address()));
    awaited(async {
        while !reads("synthetic").await? {
            clock::sleep(Duration::from_millis(50)).await;
        }
        anyhow::Ok(())
    })
    .await
}

/// A person signs out at a node without its line. It holds there at once and
/// over a restart, and the main hears it later, of this session alone.
#[tasks::test]
#[ignore = "requires the staged session Pack"]
async fn a_sign_out_without_the_line_holds_and_is_told_later() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = prepare(root.path())?;
    node::allow(&cfg)?;
    let settings: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    let persons =
        Path::new(settings["signin"]["state_dir"].as_str().context("state")?).join("persons");
    let name = |browser: &str| {
        use sha2::{Digest, Sha256};
        format!("{:x}", Sha256::digest(browser.as_bytes()))
    };
    fs::copy(
        persons.join(name("synthetic")),
        persons.join(name("leaves")),
    )?;
    let main = Process::start(&cfg).await?;
    let line = line(&main)?;
    let node = node::Node::start(&cfg, main.addr, "one").await?;
    let list = json!({"tag":"list"});
    let reads = async |node: &node::Node, browser: &str| -> Result<u16> {
        let got = ask_as(browser, &node.address(), service::PATH, &list, 0).await?;
        ensure!(
            got.status != 200 || got.number("matrix-age").is_some(),
            "not from the copy"
        );
        Ok(got.status)
    };
    let both = async |node: &node::Node, leaves: u16| {
        awaited(async {
            while reads(node, "synthetic").await? != 200 || reads(node, "leaves").await? != leaves {
                clock::sleep(Duration::from_millis(50)).await;
            }
            anyhow::Ok(())
        })
        .await
    };
    both(&node, 200).await?;

    line.send_replace(Line::Cut);
    let out = ask_as("leaves", &node.address(), "/auth/sign-out", &json!({}), 0).await?;
    assert_eq!(out.status, 204);
    assert!(out.head.contains("__host-session=; "), "{}", out.head);
    assert_eq!(reads(&node, "leaves").await?, 401);
    assert_eq!(reads(&node, "synthetic").await?, 200);
    node.kill().await?;
    let node = node::Node::begin(&cfg, main.addr, "one").await?;
    both(&node, 401).await?;
    assert!(
        persons.join(name("leaves")).exists(),
        "the main cannot know it"
    );

    line.send_replace(Line::To(main.address()));
    awaited(async {
        while persons.join(name("leaves")).exists() {
            clock::sleep(Duration::from_millis(50)).await;
        }
        anyhow::Ok(())
    })
    .await?;
    let asked = ask_as("leaves", &main.address(), service::PATH, &list, 0).await?;
    assert_eq!(asked.status, 401);
    let asked = ask_as("synthetic", &main.address(), service::PATH, &list, 0).await?;
    assert_eq!(asked.status, 200);
    // Once the main said that it is gone, nothing is left to tell.
    let own = root.path().join("one/auth/persons");
    awaited(async {
        while own.join(format!(".left-{}", name("leaves"))).exists() {
            clock::sleep(Duration::from_millis(50)).await;
        }
        anyhow::Ok(())
    })
    .await?;
    both(&node, 401).await?;

    // Started sign-ins count by device, which only a node may name.
    let busy = async |at: &stand::Address, device: &str| -> Result<bool> {
        let mut stream = at.connect().await?;
        let ask = format!(
            "GET /auth/sign-in HTTP/1.1\r\nHost: {NAME}\r\nMatrix-Device: {device}\r\nConnection: close\r\n\r\n"
        );
        stream.write_all(ask.as_bytes()).await?;
        let mut text = String::new();
        awaited(stream.read_to_string(&mut text)).await?;
        Ok(text.contains("too many started"))
    };
    let mut made_up = Vec::new();
    for device in ["a", "b", "c"] {
        made_up.push(busy(&main.address(), device).await?);
    }
    assert_eq!(made_up, [false, false, true]);
    assert!(
        !busy(&node.address(), "d").await?,
        "the node names its device"
    );
    Ok(())
}

/// Answers for nodes that nobody takes off the line: the main has made them,
/// and keeps neither its writer nor a state of the ledger for them.
#[tasks::test]
#[ignore = "requires the staged session Pack"]
async fn a_slow_line_holds_nothing_on_the_main() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = prepare(root.path())?;
    node::allow(&cfg)?;
    let settings: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    let file = Path::new(settings["ledger"].as_str().context("ledger")?).join("ledger.sqlite");
    let ledger = rusqlite::Connection::open(file)?;
    let main = Process::start(&cfg).await?;
    let (key, encryption) = enroll(&main, root.path()).await?;
    let _ws = online(&main, &key, &encryption).await?;
    let create = json!({"tag":"create","session":"n-a","operation":"one","provider":"codex","first":"first text"});
    api(&main, &create).await?;
    // No compression makes these pages small.
    ledger.execute_batch(
        "CREATE TABLE filler(x); WITH n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<2000)
         INSERT INTO filler SELECT randomblob(4000) FROM n;",
    )?;
    ledger.busy_timeout(Duration::ZERO)?;
    let last: u32 = ledger.query_row("PRAGMA page_count", [], |r| r.get(0))?;
    let token = admin(&cfg, "issue", "node", "slow").await?;
    let mut lines = Vec::new();
    for n in 0..6 {
        let pages: Vec<u32> = (last - 256 * (n + 1)..last - 256 * n).collect();
        let body = serde_json::to_string(&pages)?;
        // It holds 128 KiB that nobody reads.
        let mut line = main.connect().await?;
        let text = format!(
            "POST /v1/node/parts HTTP/1.1\r\nHost: {NAME}\r\nmatrix-node: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            token.trim(),
            body.len()
        );
        line.write_all(text.as_bytes()).await?;
        let mut first = [0; 15];
        awaited(line.read_exact(&mut first)).await?;
        assert_eq!(&first, b"HTTP/1.1 200 OK");
        lines.push(line);
    }
    for n in 0..5 {
        let prompt = json!({"tag":"prompt","session":"n-a","operation":format!("p-{n}"),"text":format!("text {n}")});
        api(&main, &prompt).await?;
        // Only a log that no reading needs any more can be emptied.
        awaited(async {
            loop {
                let free: rusqlite::Result<bool> =
                    ledger.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| {
                        Ok(r.get::<_, i64>(0)? == 0)
                    });
                if free == Ok(true) {
                    return anyhow::Ok(());
                }
                clock::sleep(Duration::from_millis(20)).await;
            }
        })
        .await?;
    }
    // All that time most of each answer was still on its way.
    for mut line in lines {
        let mut rest = Vec::new();
        line.read_to_end(&mut rest).await?;
        assert!(rest.len() > 1_000_000, "{}", rest.len());
    }
    main.stop().await
}
