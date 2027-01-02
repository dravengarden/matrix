//! A connected Machine that reads slowly or not at all, over real sockets.
//! A relay with a small buffer stands for its path and can stop reading.
use super::*;
use tokio::{
    net::{TcpListener, TcpSocket},
    sync::watch,
};

struct Route {
    addr: SocketAddr,
    flow: watch::Sender<bool>,
}
impl Route {
    async fn to(host: SocketAddr) -> Result<Self> {
        let front = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let addr = front.local_addr()?;
        let (flow, open) = watch::channel(true);
        tokio::spawn(async move {
            while let Ok((machine, _)) = front.accept().await {
                let mut open = open.clone();
                let socket = TcpSocket::new_v4().unwrap();
                socket.set_recv_buffer_size(4096).unwrap();
                let Ok(service) = socket.connect(host).await else {
                    continue;
                };
                let (mut from_service, mut to_service) = service.into_split();
                let (mut from_machine, mut to_machine) = machine.into_split();
                tokio::spawn(async move {
                    let _ = tokio::io::copy(&mut from_machine, &mut to_service).await;
                });
                tokio::spawn(async move {
                    let mut buf = vec![0; 65536];
                    while open.wait_for(|v| *v).await.is_ok() {
                        let Ok(n @ 1..) = from_service.read(&mut buf).await else {
                            break;
                        };
                        if to_machine.write_all(&buf[..n]).await.is_err() {
                            break;
                        }
                    }
                });
            }
        });
        Ok(Self { addr, flow })
    }
    fn stop(&self) {
        self.flow.send_replace(false);
    }
    fn go(&self) {
        self.flow.send_replace(true);
    }
    async fn online(&self, host: &mut Process, key: &Path, enc: &str) -> Result<Socket> {
        let direct = std::mem::replace(&mut host.addr, self.addr);
        let ws = online(host, key, enc).await;
        host.addr = direct;
        ws
    }
}

struct Rig {
    host: Process,
    ws: Socket,
    path: Route,
    key: PathBuf,
    enc: String,
    cfg: PathBuf,
}
fn limits(cfg: &Path, write_ms: u64, places: usize) -> Result<()> {
    let mut data: Value = serde_json::from_slice(&fs::read(cfg)?)?;
    data["uploads"] = json!(true);
    let policy = &mut data["account"]["policy"];
    policy["write_ms"] = json!(write_ms);
    policy["limits"] = json!({"sessions_at_once":places,"turns_at_once":places,"starts_per_hour":100,"sessions_kept":100});
    fs::write(cfg, data.to_string())?;
    Ok(())
}
async fn rig(root: &Path, write_ms: u64, places: usize, cfg: PathBuf) -> Result<Rig> {
    limits(&cfg, write_ms, places)?;
    let mut host = Process::start(&cfg).await?;
    let (key, enc) = enroll(&host, root).await?;
    let path = Route::to(host.addr).await?;
    let mut ws = path.online(&mut host, &key, &enc).await?;
    for n in 0..places {
        let id = name(n);
        ask(
            &host,
            &json!({"tag":"create","session":id,"operation":"one","provider":"codex"}),
        )
        .await?;
        let start = workers::next(&mut ws, "ensure_session").await?;
        send(
            &mut ws,
            json!({"type":"snapshot","worker":snapshot(&start)}),
        )
        .await?;
        said(&mut ws, &id, 1, json!({"event":"ready"})).await?;
    }
    Ok(Rig {
        host,
        ws,
        path,
        key,
        enc,
        cfg,
    })
}
fn name(n: usize) -> String {
    format!("n-{}", char::from(b'a' + u8::try_from(n % 26).unwrap())) + &"x".repeat(n / 26)
}
async fn said(ws: &mut Socket, id: &str, seq: u64, body: Value) -> Result<()> {
    send(ws,json!({"type":"worker_event","session_id":id,"worker_epoch":"w","runtime_seq":seq,"event":body})).await
}
/// Names the account only when there are two.
pub(super) async fn ask(host: &Process, command: &Value) -> Result<Value> {
    match api(host, command).await {
        Err(e) if e.to_string().contains("ambiguous") => {
            accounts::scoped(host, UUID, command).await
        }
        reply => reply,
    }
}
async fn upload(host: &Process, data: &str) -> Result<String> {
    let digest = format!("{:x}", Sha256::digest(data));
    let mut s = TcpStream::connect(host.addr).await?;
    let head = format!(
        "PUT /v1/uploads/{digest} HTTP/1.1\r\nHost: {NAME}\r\nOrigin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        data.len()
    );
    s.write_all(head.as_bytes()).await?;
    s.write_all(data.as_bytes()).await?;
    let mut reply = String::new();
    awaited(s.read_to_string(&mut reply)).await?;
    ensure!(reply.starts_with("HTTP/1.1 200"), "{reply}");
    Ok(digest)
}
async fn picture(host: &Process, size: usize) -> Result<String> {
    let data = "p".repeat(size);
    let digest = upload(host, &data).await?;
    ask(host, &json!({"tag":"prompt","session":"n-a","operation":"picture","text":"LOOK","content":[{"type":"image","digest":digest,"name":"a.png"}]})).await?;
    Ok(STANDARD.encode(data))
}
async fn next_prompt(ws: &mut Socket) -> Result<Value> {
    loop {
        let frame = read(ws).await?;
        if frame["frame"]["command"]["command"] == "prompt" {
            return Ok(frame["frame"]["command"].clone());
        }
    }
}
/// The frame is on its way, and the stopped line holds it there.
async fn sending(host: &Process) -> Result<()> {
    awaited(async {
        while state(host).await? != "sending" {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        Ok(())
    })
    .await
}
async fn state(host: &Process) -> Result<String> {
    let page = ask(host, &json!({"tag":"history","session":"n-a"})).await?;
    Ok(page["items"][0]["state"]["tag"].as_str().unwrap().into())
}
/// The pages do not wait until a large frame is ready.
async fn sending(host: &Process) -> Result<()> {
    timeout(Duration::from_secs(10), async {
        while state(host).await? == "waiting" {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        Ok::<_, anyhow::Error>(())
    })
    .await??;
    assert_eq!(state(host).await?, "sending");
    Ok(())
}

/// Sockets that never send a request, more than there are places.
#[tokio::test]
#[ignore = "staged session Pack"]
async fn silent_sockets_keep_nobody_out() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = prepare(root.path())?;
    limits(&cfg, 15_000, 1)?;
    let host = Process::start(&cfg).await?;
    let mut silent = Vec::new();
    for _ in 0..600 {
        silent.push(TcpStream::connect(host.addr).await?);
    }
    let claim = "others get in beside the silent ones, not when their 75 s are over";
    let _ws = within(Duration::from_secs(40), claim, async {
        assert_eq!(host.health().await?["blocked"], false);
        let (key, enc) = enroll(&host, root.path()).await?;
        let mut ws = online(&host, &key, &enc).await?;
        let create = json!({"tag":"create","session":"n-a","operation":"one","provider":"codex"});
        ask(&host, &create).await?;
        workers::next(&mut ws, "ensure_session").await?;
        anyhow::Ok(ws)
    })
    .await?;
    drop(silent);
    host.stop().await
}

/// More of the longest plain prompts than the kernel takes at once.
#[tokio::test]
#[ignore = "staged session Pack"]
async fn slow_machine_gets_every_longest_prompt() -> Result<()> {
    let root = tempfile::tempdir()?;
    let places = 60;
    let mut r = rig(root.path(), 15_000, places, prepare(root.path())?).await?;
    r.path.stop();
    // Each character takes six bytes in JSON.
    let text = format!("a{}", "\u{1}".repeat(8191));
    for n in 0..places {
        ask(
            &r.host,
            &json!({"tag":"prompt","session":name(n),"operation":"p","text":text}),
        )
        .await?;
    }
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert!(r.host.health().await?["machine_away_since_ms"]["fixture"].is_null());
    r.path.go();
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..places {
        let prompt = next_prompt(&mut r.ws).await?;
        assert_eq!(prompt["content"][0]["text"], text);
        assert!(seen.insert(prompt["session_id"].as_str().unwrap().to_owned()));
    }
    r.host.stop().await
}

/// The largest picture, a pause in its middle, and everything the Machine
/// says meanwhile. The same line goes on afterwards.
#[tokio::test]
#[ignore = "staged session Pack"]
async fn slow_machine_gets_the_largest_picture_once() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = rig(root.path(), 15_000, 1, prepare(root.path())?).await?;
    r.path.stop();
    let data = picture(&r.host, 8 << 20).await?;
    sending(&r.host).await?;
    for seq in 2..40 {
        r.ws.send(Message::Ping(b"there?".to_vec().into())).await?;
        said(&mut r.ws, "n-a", seq, json!({"event":"update","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"x"}}})).await?;
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    r.path.go();
    let prompt = next_prompt_or_pong(&mut r.ws).await?;
    assert_eq!(prompt["content"].as_array().unwrap().len(), 2);
    assert!(
        prompt["content"]
            .as_array()
            .unwrap()
            .iter()
            .any(|b| b["data"] == data)
    );
    let id = &prompt["command_id"];
    let mut pong = false;
    said(
        &mut r.ws,
        "n-a",
        40,
        json!({"event":"turn_started","turn_id":id,"command_id":id}),
    )
    .await?;
    said(
        &mut r.ws,
        "n-a",
        41,
        json!({"event":"turn_ended","turn_id":id,"stop_reason":"EndTurn"}),
    )
    .await?;
    ask(
        &r.host,
        &json!({"tag":"prompt","session":"n-a","operation":"after","text":"AFTER"}),
    )
    .await?;
    let next = awaited(async {
        loop {
            match r.ws.next().await.context("closed")?? {
                Message::Pong(p) => pong |= &p[..] == b"there?",
                Message::Text(t) => {
                    let v: Value = serde_json::from_str(&t)?;
                    if v["frame"]["command"]["command"] == "prompt" {
                        return Ok::<_, anyhow::Error>(v["frame"]["command"].clone());
                    }
                }
                _ => {}
            }
        }
    })
    .await?;
    assert_eq!(next["content"][0]["text"], "AFTER");
    assert!(pong, "the answer to the ping is missing");
    r.host.stop().await
}
async fn next_prompt_or_pong(ws: &mut Socket) -> Result<Value> {
    awaited(async {
        loop {
            if let Message::Text(t) = ws.next().await.context("closed")?? {
                let v: Value = serde_json::from_str(&t)?;
                if v["frame"]["command"]["command"] == "prompt" {
                    return Ok(v["frame"]["command"].clone());
                }
            }
        }
    })
    .await
}

/// Another Machine and its account work while the first one is stuck in the
/// middle of a frame. The write limit ends the stuck line, and nothing of it
/// is sent again.
#[tokio::test]
#[ignore = "staged session Pack"]
async fn slow_machine_does_not_hold_up_another() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = rig(root.path(), 10_000, 1, accounts::pair(root.path(), true)?).await?;
    let host = &r.host;
    let mut second = accounts::second_line(host, root.path()).await?;
    accounts::other(host, json!({"tag":"open","number":1,"approval":"allowed"})).await?;
    accounts::adopt(host, &mut second, false).await?;
    let launch = accounts::start(host, &mut second, "n-other", true, accounts::SECOND).await?;
    send(
        &mut second,
        json!({"type":"snapshot","worker":snapshot(&launch)}),
    )
    .await?;
    said(&mut second, "n-other", 1, json!({"event":"ready"})).await?;
    r.path.stop();
    picture(host, 8 << 20).await?;
    sending(host).await?;
    accounts::scoped(
        host,
        accounts::SECOND,
        &json!({"tag":"prompt","session":"n-other","operation":"say","text":"test"}),
    )
    .await?;
    let prompt = next_prompt(&mut second).await?;
    assert_eq!(prompt["session_id"], "n-other");
    // So the second Machine did not wait for the end of the stuck write.
    sending(host).await?;
    let claim = "the write limit of 10 s ends the stuck line, not the 30 s of silence";
    within(Duration::from_secs(18), claim, async {
        while host.health().await?["machine_away_since_ms"]["fixture"].is_null() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        Ok::<_, anyhow::Error>(())
    })
    .await?;
    // The interrupted send settles in a step of its own, after the Machine is away.
    timeout(Duration::from_secs(5), async {
        while state(host).await? != "unknown" {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        Ok::<_, anyhow::Error>(())
    })
    .await??;
    assert!(host.health().await?["machine_away_since_ms"]["second"].is_null());
    r.path.go();
    r.ws = online(&r.host, &r.key, &r.enc).await?;
    never_again(&r.host, &mut r.ws).await?;
    r.host.stop().await
}

async fn never_again(host: &Process, ws: &mut Socket) -> Result<()> {
    let again = timeout(Duration::from_millis(2500), async {
        loop {
            if next_prompt(ws).await.is_ok() {
                return;
            }
        }
    })
    .await;
    assert!(again.is_err(), "sent twice");
    assert_eq!(state(host).await?, "unknown");
    Ok(())
}

/// The service dies while a part of the frame is out.
#[tokio::test]
#[ignore = "staged session Pack"]
async fn slow_kill_in_the_middle_of_a_frame() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = rig(root.path(), 15_000, 1, prepare(root.path())?).await?;
    r.path.stop();
    picture(&r.host, 8 << 20).await?;
    sending(&r.host).await?;
    r.host.child.kill().await?;
    r.path.go();
    // The Machine sees a cut frame, never a whole prompt.
    assert!(next_prompt_or_pong(&mut r.ws).await.is_err());
    r.host = Process::start(&r.cfg).await?;
    let mut ws = online(&r.host, &r.key, &r.enc).await?;
    never_again(&r.host, &mut ws).await?;
    r.host.stop().await
}
