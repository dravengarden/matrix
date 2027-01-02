//! Two nodes and the main behind them. A page sees the same on each, never an
//! older state than it saw before, and can read on while the main is away.
use super::{super::node, *};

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
async fn ask(at: SocketAddr, path: &str, body: &Value, seen: u64) -> Result<Reply> {
    let body = body.to_string();
    let mut stream = TcpStream::connect(at).await?;
    let text = format!(
        "POST {path} HTTP/1.1\r\nHost: {NAME}\r\nOrigin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\nmatrix-seen: {seen}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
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

#[tokio::test]
#[ignore = "requires the staged session Pack"]
async fn pages_read_from_nodes_as_from_the_main() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = prepare(root.path())?;
    node::allow(&cfg)?;
    let main = Process::start(&cfg).await?;
    // The nodes find it there again after a restart.
    let mut settings: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    settings["listen"] = json!(main.addr);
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

    let one = node::Node::start(&cfg, main.addr, "one").await?;
    let two = node::Node::start(&cfg, main.addr, "two").await?;
    let history = json!({"tag":"history","session":"n-a"});
    let reads = [
        (service::PATH, json!({"tag":"list"})),
        (service::PATH, history.clone()),
        ("/v1/transcript", json!({"session":"n-a"})),
    ];
    let told = ask(main.addr, service::PATH, &history, 0).await?;
    let mut seen = told.number("matrix-seen").context("no number")?;
    for (path, body) in &reads {
        let want = ask(main.addr, path, body, 0).await?;
        assert_eq!(want.status, 200, "{body}");
        assert_eq!(
            want.number("matrix-age"),
            None,
            "the main has the state of now"
        );
        for node in [&one, &two] {
            let got = ask(node.addr, path, body, seen).await?;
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
        let done = ask(by.addr, service::PATH, &prompt, seen).await?;
        assert_eq!(done.status, 200, "{}", done.body);
        for node in [by, next] {
            let page = ask(node.addr, service::PATH, &history, seen).await?;
            seen = seen.max(page.number("matrix-seen").context("no number")?);
            assert!(has(&page.body, &operation), "an older state: {}", page.body);
        }
    }

    // Without the main everything that was here can be read, and nothing is accepted.
    awaited(async {
        while ask(one.addr, service::PATH, &history, 0)
            .await?
            .number("matrix-seen")
            < Some(seen)
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        anyhow::Ok(())
    })
    .await?;
    let lost = json!({"tag":"prompt","session":"n-a","operation":"lost","text":"last text"});
    drop(ws);
    main.stop().await?;
    for (path, body) in &reads {
        let got = ask(one.addr, path, body, seen).await?;
        assert_eq!(got.status, 200, "{body}");
        assert!(got.number("matrix-age").is_some(), "{body}");
    }
    assert_eq!(ask(one.addr, service::PATH, &lost, seen).await?.status, 502);

    // The main began anew, and the nodes go on by themselves.
    let main = Process::start(&cfg).await?;
    api(&main, &lost).await?;
    for node in [&one, &two] {
        awaited(async {
            loop {
                let page = ask(node.addr, service::PATH, &history, seen).await?;
                if has(&page.body, "lost") && page.number("matrix-age").is_some() {
                    return anyhow::Ok(());
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await?;
    }
    main.stop().await
}
