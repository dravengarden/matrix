//! The real service with a stand-in for the translator.
use super::*;
use axum::{Router, body::Body, extract::Request, response::IntoResponse};
use std::sync::{Arc, Mutex};

const HERE: &str = "/v1/settings/translation";
const DOCUMENTS: &str = "/v1/translation/documents";
const ID: &str = "00112233445566778899aabbccddeeff";

fn signed_in() -> String {
    format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n")
}
/// A proxy in the environment that nobody answers.
async fn begin(cfg: &Path) -> Result<Process> {
    let mut program = tokio::process::Command::new(BIN);
    for name in ["HTTP_PROXY", "http_proxy", "ALL_PROXY", "all_proxy"] {
        program.env(name, "http://127.0.0.1:9");
    }
    Process::launch(cfg, program).await
}
async fn offered(host: &Process) -> Result<bool> {
    let (code, body) = host.request("/v1/projects", None, &signed_in()).await?;
    ensure!(code == 200, "{code} {body}");
    Ok(serde_json::from_str::<Value>(&body)?["settings_translation"] == true)
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn a_wrong_setting_a_restart_and_a_silent_translator_leave_the_service_alone() -> Result<()> {
    let root = tempfile::tempdir()?;
    let socket = root.path().join("translator.sock");
    let listener = tokio::net::UnixListener::bind(&socket)?;
    let seen = Arc::new(Mutex::new(Vec::<(String, String, String)>::new()));
    let log = seen.clone();
    let app = Router::new().fallback(move |request: Request| {
        let head = |name: &str| {
            let value = request.headers().get(name);
            value.map_or("", |v| v.to_str().unwrap()).to_owned()
        };
        let line = format!("{} {}", request.method(), request.uri());
        let stream = line.ends_with("reader=r");
        let erase = line.starts_with("DELETE /v1/documents");
        (log.lock().unwrap()).push((line, head("x-torres-owner"), head("x-destination")));
        async move {
            if erase {
                return axum::http::StatusCode::NO_CONTENT.into_response();
            }
            if stream {
                let first = futures_util::stream::iter([Ok::<_, std::io::Error>(
                    "event: ready\ndata: {\"revision\":1,\"degraded\":null}\n\n",
                )]);
                let body = Body::from_stream(first.chain(futures_util::stream::pending()));
                return ([("content-type", "text/event-stream")], body).into_response();
            }
            axum::Json(json!({"id":ID,"degraded":null,"states":[],"units":[
                {"index":0,"kind":"prose","from":0,"to":4,"linePrefix":"","key":"k"}]}))
            .into_response()
        }
    });
    tokio::spawn(async move { axum::serve(listener, app).await });

    let cfg = prepare(root.path())?;
    let mut settings: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    settings["settings_translation"] = json!({"socket":socket,"destination":"provider.invalid"});
    fs::write(&cfg, settings.to_string())?;

    // A fault in these settings costs translation and nothing else.
    let good = settings["settings_translation"].clone();
    for (field, wrong) in [("destination", json!(null)), ("socket", json!("relative"))] {
        settings["settings_translation"][field] = wrong;
        fs::write(&cfg, settings.to_string())?;
        let host = begin(&cfg).await?;
        assert!(!offered(&host).await?);
        assert_eq!(host.request(HERE, None, &signed_in()).await?.0, 404);
        host.stop().await?;
        settings["settings_translation"] = good.clone();
    }
    fs::write(&cfg, settings.to_string())?;

    let host = begin(&cfg).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let ws = online(&host, &key, &enc).await?;
    let create = json!({"tag":"create","session":"n-a","provider":"codex","operation":"create","first":"kept"});
    api(&host, &create).await?;
    assert!(offered(&host).await?);
    let (code, body) = host.request(HERE, None, &signed_in()).await?;
    ensure!(code == 200, "{body}");
    let view: Value = serde_json::from_str(&body)?;
    assert_eq!(view["values"], json!({"enabled":false,"default_mode":"en"}));
    let on = json!({"enabled":true,"default_mode":"zh"});
    let edit =
        json!({"dataset":view["dataset"],"operation":"on","expected_revision":0,"values":on});
    let (code, _) = host
        .request_method("PUT", NAME, HERE, Some(&edit.to_string()), &signed_in())
        .await?;
    assert_eq!(
        code, 428,
        "turning on needs a recent approval of the issuer"
    );
    let document = |library: &str| {
        json!({"library":library,"path":"plan.md","lineage":"reader","revision":1,"source":"Text",
            "frontmatter":false,"mode":"lazy","focus":{"reader":"r","seq":1,"visible":[0],"nearby":[]}})
        .to_string()
    };
    let post = async |host: &Process, library: &str| {
        host.request(DOCUMENTS, Some(&document(library)), &signed_in())
            .await
    };
    assert_eq!(post(&host, "session:n-a").await?.0, 409);
    assert!(
        seen.lock().unwrap().is_empty(),
        "off means that nothing leaves"
    );
    drop(ws);
    host.stop().await?;
    // As if the issuer had approved.
    let db = Journal::open(&root.path().join("ledger"), &root.path().join("witness"))?;
    db.write_with(|tx| {
        tx.execute(
            "INSERT INTO reader_settings VALUES(?,1,?)",
            (view["dataset"].as_str(), serde_json::to_vec(&on)?),
        )?;
        // A session that was deleted while the translator was away.
        tx.execute(
            "INSERT INTO reader_sent(person,library,place) VALUES('p','gone','here')",
            [],
        )?;
        Ok(())
    })?;
    drop(db);

    let mut erases = 0;
    let mut owners = std::collections::BTreeSet::new();
    for _ in 0..2 {
        let host = begin(&cfg).await?;
        let (code, body) = post(&host, "session:n-a").await?;
        ensure!(code == 200, "{code} {body}");
        assert_eq!(serde_json::from_str::<Value>(&body)?["id"], ID);
        assert_eq!(post(&host, "session:n-unknown").await?.0, 422);
        let mut stream = host.connect().await?;
        let line = format!("GET {DOCUMENTS}/{ID}/events?reader=r HTTP/1.1\r\nHost: {NAME}\r\n");
        (stream.write_all(format!("{line}{}\r\n", signed_in()).as_bytes())).await?;
        let mut text = Vec::new();
        awaited(async {
            while !String::from_utf8_lossy(&text).contains("event: ready") {
                ensure!(stream.read_buf(&mut text).await? > 0, "no stream");
            }
            Ok(())
        })
        .await?;
        // Everything else goes on beside the open stream, also the end.
        let claim = "other requests go on beside a silent translator, not after its 15 s";
        assert!(within(Duration::from_secs(10), claim, offered(&host)).await?);
        let begun = clock::Instant::now();
        host.stop().await?;
        assert!(begun.elapsed() < Duration::from_secs(5));
        for (line, owner, destination) in seen.lock().unwrap().drain(..) {
            if line == "DELETE /v1/documents?library=gone" {
                erases += 1;
                continue;
            }
            assert!(line.contains(" /v1/translations"), "{line}");
            assert_eq!(destination, "provider.invalid");
            owners.insert(owner);
        }
    }
    assert_eq!(erases, 2, "at every start, for a week");
    assert_eq!(owners.len(), 1, "the same name after a restart");
    assert_eq!(owners.first().map(String::len), Some(64));
    Ok(())
}

/// The stand-in for the provider and the built companion, as `check.sh` leaves
/// them. Both end with this.
struct Companion {
    bundle: PathBuf,
    settings: PathBuf,
    socket: PathBuf,
    _provider: tokio::process::Child,
}
impl Companion {
    async fn new(root: &Path) -> Result<Self> {
        let bundle = PathBuf::from(std::env::var("TRANSLATOR_FIXTURE")?);
        let mut provider = tokio::process::Command::new("node")
            .arg(bundle.join("fake-openai.js"))
            .args(["--serve", "0", "0"])
            .stdout(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn()?;
        let said = provider.stdout.take().context("no output")?;
        let mut lines = tokio::io::BufReader::new(said).lines();
        let address = timeout(Duration::from_secs(20), lines.next_line()).await??;
        let key = root.join("provider-key");
        fs::write(&key, "a-key-that-is-none-at-all")?;
        fs::set_permissions(&key, std::os::unix::fs::PermissionsExt::from_mode(0o600))?;
        let spending = root.join("spending");
        fs::write(&spending, "")?;
        let settings = root.join("translator.json");
        let price = json!({"input":0.1,"cachedInput":0.01,"cacheWrite":0.125,"output":0.5});
        let content = json!({"provider":address,"model":"stand-in","price":price,
            "limits":{"dailyUsd":1,"monthlyUsd":1},"concurrency":2,"database":root.join("texts.sqlite"),"spending":spending,
            "max_database_mb":64,"api_key_file":key,"wiki":null});
        fs::write(&settings, content.to_string())?;
        let socket = root.join("translator.sock");
        Ok(Self {
            bundle,
            settings,
            socket,
            _provider: provider,
        })
    }
    async fn run(&self) -> Result<tokio::process::Child> {
        let _ = fs::remove_file(&self.socket);
        let child = tokio::process::Command::new("node")
            .arg(self.bundle.join("main.js"))
            .arg(&self.settings)
            .arg("--socket")
            .arg(&self.socket)
            .kill_on_drop(true)
            .spawn()?;
        timeout(Duration::from_secs(20), async {
            while tokio::net::UnixStream::connect(&self.socket).await.is_err() {
                clock::sleep(Duration::from_millis(20)).await;
            }
        })
        .await?;
        Ok(child)
    }
    fn destination(&self) -> Result<String> {
        let settings: Value = serde_json::from_slice(&fs::read(&self.settings)?)?;
        let address = settings["provider"].as_str().context("no provider")?;
        let host = address.trim_start_matches("http://").split('/').next();
        Ok(host.context("no host")?.into())
    }
}

/// From the page's request to the provider and back, with the real programs.
#[tokio::test]
#[ignore = "staged Pack"]
async fn the_companion_translates_keeps_and_forgets_a_document() -> Result<()> {
    const WORDS: &str = "Keep the unmistakable `old --words` and 42 numbers.";
    let root = tempfile::tempdir()?;
    let companion = Companion::new(root.path()).await?;
    let cfg = prepare(root.path())?;
    let mut settings: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    settings["settings_translation"] =
        json!({"socket":companion.socket,"destination":companion.destination()?});
    fs::write(&cfg, settings.to_string())?;

    // It is offered before the companion runs, and only documents fail.
    let host = begin(&cfg).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let ws = online(&host, &key, &enc).await?;
    let create = json!({"tag":"create","session":"n-a","provider":"codex","operation":"create","first":"kept"});
    api(&host, &create).await?;
    assert!(offered(&host).await?);
    let view: Value = serde_json::from_str(&host.request(HERE, None, &signed_in()).await?.1)?;
    assert_eq!(view["destination"], companion.destination()?);
    drop(ws);
    host.stop().await?;
    let ledger = || Journal::open(&root.path().join("ledger"), &root.path().join("witness"));
    let on = json!({"enabled":true,"default_mode":"bilingual"});
    ledger()?.write_with(|tx| {
        // As if the issuer had approved.
        tx.execute(
            "INSERT INTO reader_settings VALUES(?,1,?)",
            (view["dataset"].as_str(), serde_json::to_vec(&on)?),
        )?;
        Ok(())
    })?;

    let document = json!({"library":"session:n-a","path":"plan.md","lineage":"reader","revision":1,
        "source":format!("# Plan\n\n{WORDS}\n"),"frontmatter":false,"mode":"progressive",
        "focus":{"reader":"r","seq":1,"visible":[0,1],"nearby":[]}})
    .to_string();
    let host = begin(&cfg).await?;
    let post = async || host.request(DOCUMENTS, Some(&document), &signed_in()).await;
    assert_eq!(post().await?.0, 503, "the original stays");
    assert!(offered(&host).await?);

    let mut running = companion.run().await?;
    let translated = async || -> Result<Value> {
        timeout(Duration::from_secs(30), async {
            loop {
                let (code, body) = post().await?;
                ensure!(code == 200, "{code} {body}");
                let body: Value = serde_json::from_str(&body)?;
                let states = body["states"].as_array().context("no states")?;
                if states.len() == 2 && states.iter().all(|s| s["status"] == "verified") {
                    return Ok(body["states"].clone());
                }
                clock::sleep(Duration::from_millis(100)).await;
            }
        })
        .await?
    };
    let first = translated().await?;
    assert_eq!(first[1]["translation"], format!("译文：{WORDS}"));
    let usage = async || -> Result<Value> {
        let (code, body) = host
            .request("/v1/translation/usage", None, &signed_in())
            .await?;
        ensure!(code == 200, "{code} {body}");
        Ok(serde_json::from_str(&body)?)
    };
    let spent = usage().await?["day_micros"].clone();
    assert!(spent.as_u64() > Some(0), "{spent}");

    // What is stored comes back after a restart there, and costs nothing.
    running.kill().await?;
    assert_eq!(post().await?.0, 503);
    let _running = companion.run().await?;
    let (code, body) = post().await?;
    ensure!(code == 200, "{code} {body}");
    let body: Value = serde_json::from_str(&body)?;
    let words = |states: &Value| -> Vec<Value> {
        let states = states.as_array().unwrap().iter();
        states.map(|s| s["translation"].clone()).collect()
    };
    assert_eq!(words(&body["states"]), words(&first));
    assert_eq!(usage().await?["day_micros"], spent);
    host.stop().await?;

    let stored = || -> Result<bool> {
        let mut found = false;
        for file in fs::read_dir(root.path())? {
            let file = file?;
            if file
                .file_name()
                .to_string_lossy()
                .starts_with("texts.sqlite")
            {
                let bytes = fs::read(file.path())?;
                found |= (bytes.windows(12)).any(|part| part == b"unmistakable");
            }
        }
        Ok(found)
    };
    assert!(stored()?);
    // What the deletion of a session leaves behind, see the unit tests.
    ledger()?.write_with(|tx| {
        let sent = tx.execute("UPDATE reader_sent SET session=NULL,pin=NULL", [])?;
        ensure!(sent == 1, "{sent} documents");
        Ok(())
    })?;
    let host = begin(&cfg).await?;
    timeout(Duration::from_secs(20), async {
        while stored()? {
            clock::sleep(Duration::from_millis(100)).await;
        }
        anyhow::Ok(())
    })
    .await??;
    host.stop().await?;
    way_back(root.path(), &cfg, &settings).await
}

/// The release before reads this ledger, runs on it, and the new one goes on.
async fn way_back(root: &Path, cfg: &Path, settings: &Value) -> Result<()> {
    let old = PathBuf::from(std::env::var_os("ROLLBACK_SERVICE").context("no rollback binary")?);
    let ledger = || Journal::open(&root.join("ledger"), &root.join("witness"));
    ledger()?.write_with(|tx| {
        let indexes =
            "SELECT count(*) FROM sqlite_schema WHERE type='index' AND name GLOB 'reader_sent_*'";
        ensure!(tx.query_row(indexes, [], |r| r.get::<_, i64>(0))? == 2);
        // One note of a document that is still there, beside the finished erase.
        tx.execute(
            "INSERT INTO reader_sent(person,library,place,session) VALUES('p','l','here','n-a')",
            [],
        )?;
        Ok(())
    })?;
    let mut settings = settings.clone();
    settings
        .as_object_mut()
        .context("no settings")?
        .remove("settings_translation");
    let before = root.join("before.json");
    fs::write(&before, settings.to_string())?;

    let copy = root.join("stopped");
    fs::create_dir_all(copy.join("ledger"))?;
    for file in fs::read_dir(root.join("ledger"))? {
        let file = file?;
        fs::copy(file.path(), copy.join("ledger").join(file.file_name()))?;
    }
    fs::copy(root.join("witness"), copy.join("generation"))?;
    fs::copy(root.join("witness.lock"), copy.join("generation.lock"))?;
    fs::copy(&before, copy.join("config"))?;
    let _busy = clock::Clock::current().busy();
    let read = tokio::process::Command::new(&old)
        .arg("--check-return")
        .arg(&copy)
        .output()
        .await?;
    ensure!(
        read.status.success(),
        "{}",
        String::from_utf8_lossy(&read.stderr)
    );

    let host = Process::start_with(&before, &old).await?;
    let history = json!({"tag":"history","session":"n-a"});
    assert_eq!(api(&host, &history).await?["items"][0]["text"], "kept");
    host.stop().await?;
    let host = begin(cfg).await?;
    assert!(offered(&host).await?);
    host.stop().await
}
