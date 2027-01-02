//! The Machine browser of two accounts, with a Machine and a page of our own.
use super::*;
use tokio_tungstenite::tungstenite::{
    client::IntoClientRequest, handshake::client::Request, http::HeaderValue,
};

const SECRET: &str = "typed-secret-7731";
const COOKIE: &str = "__Host-session=synthetic";

fn person() -> String {
    format!("Origin: https://{NAME}\r\nCookie: {COOKIE}\r\n")
}
async fn ask(host: &Process, account: &str, action: &str, body: Option<Value>) -> (u16, Value) {
    let path = format!("/v1/machine-browser/{account}{action}");
    let body = body.map(|b| b.to_string());
    let (code, text) = host
        .request(&path, body.as_deref(), &person())
        .await
        .unwrap();
    (code, serde_json::from_str(&text).unwrap_or(Value::Null))
}
/// The next browser command of the Machine line. Others are not for this test.
async fn next(ws: &mut Socket) -> Result<(String, Value)> {
    loop {
        let frame = read_any(ws).await?;
        let command = &frame["command"];
        if command["command"] == "browser" {
            let id = command["request_id"].as_str().context("request")?;
            return Ok((id.to_owned(), command["browser"].clone()));
        }
    }
}
async fn tell(ws: &mut Socket, browser: Value) -> Result<()> {
    let frame = json!({"type":"event","event":{"event":"browser","browser":browser}});
    ws.send(Message::Text(frame.to_string().into())).await?;
    Ok(())
}
fn state(request: &str, uuid: &str, instance: &str, state: &str) -> Value {
    json!({"kind":"state","request_id":request,"state":state,
        "instance":{"account_id":uuid,"instance_id":instance,"incarnation":u64::from(!instance.is_empty())},
        "network":"ipv4_only_v1","policy_variant":"guarded","profile_revision":3,"observed_at_ms":5})
}
fn capability(guarded: bool) -> Value {
    json!({"kind":"capability","supports_ipv4_only":true,"guarded_policy":guarded,"plugin_id":"machine-browser",
        "plugin_version":"1","generation_digest":"d","available":true,"max_instances":2})
}
fn request(host: &Process, path: &str, headers: &[(&'static str, &str)]) -> Result<Request> {
    let mut request = format!("ws://{}{path}", host.addr).into_client_request()?;
    let all = request.headers_mut();
    all.insert("host", NAME.parse()?);
    for (name, value) in headers {
        all.insert(*name, HeaderValue::from_str(value)?);
    }
    Ok(request)
}
async fn viewer(host: &Process, account: &str, shown: &Value, more: &str) -> Result<Socket> {
    let instance = &shown["state"]["instance"];
    let path = format!(
        "/v1/machine-browser/{account}/stream?machine_id=fixture&instance_id={}&incarnation={}&width=720&height=1280&scale=1{more}",
        instance["instance_id"].as_str().context("instance")?,
        instance["incarnation"]
    );
    let origin = format!("https://{NAME}");
    let headers = [
        ("cookie", COOKIE),
        ("origin", origin.as_str()),
        (
            "sec-websocket-protocol",
            "cowboy-browser-v1, cowboy-device.local",
        ),
    ];
    let (socket, answer) =
        match client_async(request(host, &path, &headers)?, host.connect().await?).await {
            Err(tokio_tungstenite::tungstenite::Error::Http(no)) => {
                let text = no.into_body().unwrap_or_default();
                anyhow::bail!("{account} {more}: {}", String::from_utf8_lossy(&text))
            }
            answer => answer?,
        };
    assert_eq!(
        answer.headers()["sec-websocket-protocol"],
        "cowboy-browser-v1"
    );
    Ok(socket)
}
async fn display(host: &Process, token: &str) -> Result<Socket> {
    let headers = [("x-cowboy-browser-stream-token", token)];
    Ok(client_async(
        request(host, "/api/machine/browser-stream", &headers)?,
        host.connect().await?,
    )
    .await?
    .0)
}
async fn open(host: &Process, ws: &mut Socket, account: &str, uuid: &str) -> Result<Value> {
    let size = json!({"width":720,"height":1280,"scale":1,"machine_id":"fixture"});
    let (reply, told) = tokio::join!(ask(host, account, "/open", Some(size)), async {
        let (id, command) = next(ws).await?;
        assert_eq!(command["kind"], "open", "{command}");
        assert_eq!(command["account_id"], uuid);
        assert_eq!(command["network"], "ipv4_only_v1");
        assert_eq!(command["policy_variant"], "guarded");
        let instance = command["instance_id"].as_str().context("instance")?;
        tell(ws, state(&id, uuid, instance, "detached")).await
    });
    told?;
    assert_eq!(reply.0, 200, "{}", reply.1);
    assert_eq!(reply.1["state"]["instance"]["account_id"], account);
    Ok(reply.1)
}
/// A viewer and its Machine half, joined.
async fn attach(
    host: &Process,
    ws: &mut Socket,
    account: &str,
    uuid: &str,
    shown: &Value,
    more: &str,
) -> Result<(Socket, Socket, String)> {
    let instance = shown["state"]["instance"]["instance_id"]
        .as_str()
        .context("instance")?;
    let (page, machine) = tokio::join!(viewer(host, account, shown, more), async {
        let (id, command) = next(ws).await?;
        assert_eq!(command["kind"], "attach", "{command}");
        let token = command["stream_token"]
            .as_str()
            .context("token")?
            .to_owned();
        let half = display(host, &token).await?;
        let mut event = state(&id, uuid, instance, "attached");
        event["attachment_id"] = command["attachment_id"].clone();
        tell(ws, event).await?;
        Ok::<_, anyhow::Error>((half, token))
    });
    let (mut page, (half, token)) = (page?, machine?);
    let first = read_any(&mut page).await?;
    assert_eq!(first["type"], "state");
    assert_eq!(first["state"]["instance"]["account_id"], account);
    Ok((page, half, token))
}
async fn picture(socket: &mut Socket) -> Result<Vec<u8>> {
    loop {
        match awaited(socket.next()).await.context("closed")?? {
            Message::Binary(bytes) => return Ok(bytes.to_vec()),
            Message::Ping(_) => {}
            other => anyhow::bail!("{other:?}"),
        }
    }
}
async fn ended(socket: &mut Socket) -> Result<Option<u16>> {
    loop {
        let claim = "the picture ends with its right or its Machine, not at the next 25 s beat";
        match within(Duration::from_secs(10), claim, socket.next()).await {
            Some(Ok(Message::Close(frame))) => return Ok(frame.map(|f| f.code.into())),
            None | Some(Err(_)) => return Ok(None),
            Some(Ok(_)) => {}
        }
    }
}
fn holds(path: &Path, text: &[u8]) -> bool {
    if path.is_dir() {
        return fs::read_dir(path)
            .unwrap()
            .any(|e| holds(&e.unwrap().path(), text));
    }
    fs::read(path).is_ok_and(|all| all.windows(text.len()).any(|w| w == text))
}

#[tokio::test]
#[ignore = "requires the staged session Pack"]
async fn browsers_stay_with_their_person_and_account() -> Result<()> {
    let root = tempfile::tempdir()?;
    let root = root.path();
    let path = accounts::pair(root, true)?;

    // Off unless configured.
    let host = Process::start(&path).await?;
    assert_eq!(ask(&host, "bound-fixture", "", None).await.0, 404);
    let list = host.request("/v1/projects", None, &person()).await?.1;
    assert!(!list.contains("machine_browser"), "{list}");
    host.stop().await?;

    let mut cfg: Value = serde_json::from_slice(&fs::read(&path)?)?;
    cfg["machine_browsers"] = json!({"fixture":"fixture","other":"fixture"});
    fs::write(&path, cfg.to_string())?;
    let log = root.join("log");
    let mut program = tokio::process::Command::new(BIN);
    program
        .env("RUST_LOG", "trace")
        .stderr(fs::File::create(&log)?);
    let host = Process::launch(&path, program).await?;
    let list = host.request("/v1/projects", None, &person()).await?.1;
    assert_eq!(
        list.matches("\"machine_browser\":true").count(),
        2,
        "{list}"
    );

    // Never an agent, and nobody without a sign-in.
    let token = admin(&path, "issue", "session", "n-a").await?;
    let agent = format!("Authorization: Bearer {token}\r\n");
    let own = "/v1/machine-browser/bound-fixture";
    for (at, body) in [("", None), ("/open", Some("{}")), ("/reset", Some("{}"))] {
        let at = format!("{own}{at}");
        assert_eq!(host.request(&at, body, &agent).await?.0, 403, "{at}");
        assert_eq!(host.http(&at, body).await?.0, 401, "{at}");
    }
    assert_eq!(ask(&host, "bound-none", "", None).await.0, 404);
    // The list of the sidebar asks no Machine, and names no account of one.
    let index = "/v1/machine-browser/index";
    assert_eq!(host.request(index, None, &agent).await?.0, 403);
    assert_eq!(host.http(index, None).await?.0, 401);
    let (code, none) = ask(&host, "index", "", None).await;
    let rows = none["browsers"].as_array().context("no list")?.clone();
    assert_eq!((code, rows.len()), (200, 2), "{none}");
    for row in &rows {
        assert_eq!(row["machines"], json!([]), "{none}");
        assert_eq!(row["state"], Value::Null);
        assert_ne!(row["id"], UUID);
    }
    assert!(!none.to_string().contains(UUID));

    let (key, encryption) = enroll(&host, root).await?;
    let mut ws = online(&host, &key, &encryption).await?;
    let read = ask(&host, "bound-fixture", "", None).await.1;
    assert_eq!(read["admission"], "browser_machine_unavailable");
    // Without its closed list of sites a guarded Machine opens nothing.
    tell(&mut ws, capability(false)).await?;
    let refused = awaited(async {
        loop {
            let size = json!({"width":720,"height":1280,"scale":1});
            let (_, reply) = ask(&host, "bound-fixture", "/open", Some(size)).await;
            if reply["error"]["code"] != "browser_machine_unavailable" {
                return reply;
            }
        }
    })
    .await;
    assert_eq!(
        refused["error"]["code"],
        "browser_destination_guard_unavailable"
    );
    tell(&mut ws, capability(true)).await?;
    clock::sleep(Duration::from_millis(200)).await;
    let ((code, read), told) = tokio::join!(ask(&host, "bound-fixture", "", None), async {
        let (id, command) = next(&mut ws).await?;
        assert_eq!(command["kind"], "query");
        let mut event = state(&id, UUID, "", "hibernated");
        event.as_object_mut().unwrap().remove("policy_variant");
        tell(&mut ws, event).await
    });
    told?;
    assert_eq!((code, &read["admission"]), (200, &Value::Null), "{read}");
    assert_eq!(read["capable_machines"], json!([{"machine_id":"fixture"}]));

    // Two accounts side by side.
    let one = open(&host, &mut ws, "bound-fixture", UUID).await?;
    let two = open(&host, &mut ws, "bound-other", accounts::SECOND).await?;
    assert_ne!(
        one["state"]["instance"]["instance_id"],
        two["state"]["instance"]["instance_id"]
    );
    let now = ask(&host, "index", "", None).await.1;
    for (row, before) in now["browsers"].as_array().unwrap().iter().zip(&rows) {
        assert_eq!(row["id"], before["id"]);
        assert_eq!(row["machines"][0]["machine_id"], "fixture", "{now}");
        assert!(row["state"].is_string(), "{now}");
    }
    let crossed = json!({"machine_id":"fixture","instance":two["state"]["instance"]});
    assert_eq!(
        ask(&host, "bound-fixture", "/hibernate", Some(crossed))
            .await
            .0,
        400
    );
    // A viewer that leaves while the Machine still answers gives the display
    // back. The next one does not have to take over.
    let (_, asked) = tokio::select! {
        early = viewer(&host, "bound-fixture", &one, "") => anyhow::bail!("{early:?}"),
        asked = next(&mut ws) => asked?,
    };
    assert_eq!(asked["kind"], "attach");
    let (_, left) = awaited(next(&mut ws)).await?;
    assert_eq!(
        (&left["kind"], &left["attachment_id"]),
        (&json!("detach"), &asked["attachment_id"])
    );
    let (mut page1, mut half1, token) =
        attach(&host, &mut ws, "bound-fixture", UUID, &one, "").await?;
    let (mut page2, mut half2, _) =
        attach(&host, &mut ws, "bound-other", accounts::SECOND, &two, "").await?;
    assert!(display(&host, &token).await.is_err(), "a token works once");
    page1.send(Message::Binary(SECRET.into())).await?;
    assert_eq!(picture(&mut half1).await?, SECRET.as_bytes());
    half2.send(Message::Binary("picture two".into())).await?;
    half1.send(Message::Binary("picture one".into())).await?;
    assert_eq!(picture(&mut page1).await?, b"picture one");
    assert_eq!(picture(&mut page2).await?, b"picture two");
    page1
        .send(Message::Text(r#"{"type":"lease"}"#.into()))
        .await?;
    let (_, lease) = next(&mut ws).await?;
    assert_eq!(
        (&lease["kind"], &lease["instance"]["account_id"]),
        (&json!("lease"), &json!(UUID))
    );

    // An address the Machine refuses. Its words reach nobody.
    let url = format!("https://sign-in.invalid/?code={SECRET}");
    let go = json!({"machine_id":"fixture","instance":one["state"]["instance"],"url":url});
    let ((code, reply), told) = tokio::join!(
        ask(&host, "bound-fixture", "/navigate", Some(go)),
        async {
            let (id, command) = next(&mut ws).await?;
            assert_eq!(command["url"], url);
            let no = json!({"type":"event","event":{"event":"command_result","request_id":id,"accepted":false,"detail":url}});
            ws.send(Message::Text(no.to_string().into())).await?;
            Ok::<_, anyhow::Error>(())
        }
    );
    told?;
    assert_eq!(
        (code, reply),
        (409, json!({"error":{"code":"browser_command_failed"}}))
    );

    // One viewer. A second one has to say that it takes over.
    assert!(viewer(&host, "bound-fixture", &one, "").await.is_err());
    let (mut page3, _half3, _) = attach(
        &host,
        &mut ws,
        "bound-fixture",
        UUID,
        &one,
        "&takeover=true",
    )
    .await?;
    ended(&mut page1).await?;
    // Closing one leaves the other account alone.
    page3.close(None).await?;
    let (id, detach) = loop {
        let (id, command) = next(&mut ws).await?;
        if command["kind"] == "detach" && command["attachment_id"] != lease["attachment_id"] {
            break (id, command);
        }
    };
    assert_eq!(detach["instance"]["account_id"], UUID);
    let instance = detach["instance"]["instance_id"].as_str().unwrap();
    tell(&mut ws, state(&id, UUID, instance, "detached")).await?;
    page2.send(Message::Binary("still here".into())).await?;
    assert_eq!(picture(&mut half2).await?, b"still here");

    // The Machine goes away: the picture ends, and its browser is asked again.
    drop(ws);
    assert_eq!(ended(&mut page2).await?, None);
    let read = ask(&host, "bound-other", "", None).await.1;
    assert_eq!(
        (&read["state"], &read["admission"]),
        (&Value::Null, &json!("machine_unavailable"))
    );

    // A sign-out ends the picture within a second or two.
    let mut ws = online(&host, &key, &encryption).await?;
    tell(&mut ws, capability(true)).await?;
    clock::sleep(Duration::from_millis(200)).await;
    let one = open(&host, &mut ws, "bound-fixture", UUID).await?;
    let (mut page, _half, _) = attach(&host, &mut ws, "bound-fixture", UUID, &one, "").await?;
    let session = root
        .join("auth/persons")
        .join(format!("{:x}", Sha256::digest(b"synthetic")));
    let signed_in = fs::read(&session)?;
    fs::remove_file(&session)?;
    assert_eq!(ended(&mut page).await?, Some(4001));
    host.stop().await?;
    fs::write(&session, signed_in)?;
    left_profiles_can_be_reset(&path, cfg, &key, &encryption).await?;
    assert!(
        !holds(root, SECRET.as_bytes()),
        "typed text or address kept"
    );
    assert!(!holds(root, token.as_bytes()), "stream token kept");
    Ok(())
}

/// Accounts leave the configuration, one after the other. The page still finds
/// and deletes their profiles, and only theirs.
async fn left_profiles_can_be_reset(
    path: &Path,
    mut cfg: Value,
    key: &Path,
    encryption: &str,
) -> Result<()> {
    let row =
        |uuid: &str, scope: &str| json!({"machine_id":"fixture","account_id":uuid,"scope":scope});
    let named = |uuid: &str| json!({"machine_id":"fixture","account_id":uuid});
    cfg["machine_browsers"] = json!({"other":"fixture"});
    fs::write(path, cfg.to_string())?;
    let host = Process::start(path).await?;
    let list = host.request("/v1/projects", None, &person()).await?.1;
    assert!(list.contains("\"machine_browser_left\":true"), "{list}");
    let (code, left) = ask(&host, "left", "", None).await;
    assert_eq!(
        (code, &left["profiles"]),
        (200, &json!([row(UUID, "fixture")]))
    );
    // Not without a sign-in, not one that is still configured.
    assert_eq!(host.http("/v1/machine-browser/left", None).await?.0, 401);
    let (code, _) = ask(&host, "left", "/reset", Some(named(accounts::SECOND))).await;
    assert_eq!(code, 404);
    // Without the Machine nothing is taken for deleted.
    let (code, no) = ask(&host, "left", "/reset", Some(named(UUID))).await;
    assert_eq!(
        (code, &no["error"]["code"]),
        (409, &json!("browser_machine_unavailable"))
    );

    // The whole setting may be gone, too.
    host.stop().await?;
    cfg.as_object_mut().unwrap().remove("machine_browsers");
    fs::write(path, cfg.to_string())?;
    let host = Process::start(path).await?;
    let left = ask(&host, "left", "", None).await.1;
    assert_eq!(left["profiles"].as_array().unwrap().len(), 2);
    assert_eq!(ask(&host, "bound-other", "", None).await.0, 404);
    let mut ws = online(&host, key, encryption).await?;
    for (reason, code, remaining) in [("failed", 409, 2), ("owner_request", 200, 1)] {
        let (reply, told) = tokio::join!(ask(&host, "left", "/reset", Some(named(UUID))), async {
            let (id, command) = next(&mut ws).await?;
            assert_eq!(
                (&command["kind"], &command["account_id"]),
                (&json!("query"), &json!(UUID))
            );
            tell(&mut ws, state(&id, UUID, "", "hibernated")).await?;
            let (id, command) = next(&mut ws).await?;
            assert_eq!(command["kind"], "reset");
            assert_eq!(command["expected_profile_revision"], 3);
            let mut event = state(&id, UUID, "", "hibernated");
            event["reason"] = json!(reason);
            tell(&mut ws, event).await
        });
        told?;
        assert_eq!(reply.0, code, "{}", reply.1);
        let left = ask(&host, "left", "", None).await.1;
        assert_eq!(left["profiles"].as_array().unwrap().len(), remaining);
    }
    host.stop().await?;
    let host = Process::start(path).await?;
    let left = ask(&host, "left", "", None).await.1;
    assert_eq!(left["profiles"], json!([row(accounts::SECOND, "other")]));
    host.stop().await?;
    Ok(())
}
