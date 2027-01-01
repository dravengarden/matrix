//! The real service with a stand-in for the translator.
use super::*;
use axum::{Router, body::Body, extract::Request, response::IntoResponse};
use std::os::unix::fs::PermissionsExt;
use std::sync::{Arc, Mutex};

const HERE: &str = "/v1/settings/translation";
const DOCUMENTS: &str = "/v1/translation/documents";
const ID: &str = "00112233445566778899aabbccddeeff";
const SECRET: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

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
async fn a_missing_token_a_restart_and_a_silent_translator_leave_the_service_alone() -> Result<()> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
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
        (log.lock().unwrap()).push((line, head("x-torres-owner"), head("authorization")));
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

    let root = tempfile::tempdir()?;
    let cfg = prepare(root.path())?;
    let token = root.path().join("torres-token");
    let mut settings: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    settings["settings_translation"] =
        json!({"address":format!("http://127.0.0.1:{port}"),"token_file":token});
    fs::write(&cfg, settings.to_string())?;

    // A fault in these settings costs translation and nothing else.
    let good = settings["settings_translation"].clone();
    for (field, wrong) in [("address", json!(null)), ("token_file", json!("relative"))] {
        settings["settings_translation"][field] = wrong;
        fs::write(&cfg, settings.to_string())?;
        let host = begin(&cfg).await?;
        assert!(!offered(&host).await?);
        host.stop().await?;
        settings["settings_translation"] = good.clone();
    }
    fs::write(&cfg, settings.to_string())?;

    // The unit hands over this word when there is no file.
    for missing in [None, Some("missing")] {
        if let Some(text) = missing {
            fs::write(&token, text)?;
            fs::set_permissions(&token, fs::Permissions::from_mode(0o440))?;
        }
        let host = begin(&cfg).await?;
        assert!(!offered(&host).await?);
        assert_eq!(host.request(HERE, None, &signed_in()).await?.0, 404);
        host.stop().await?;
    }

    fs::remove_file(&token)?;
    fs::write(&token, format!("{SECRET}\n"))?;
    fs::set_permissions(&token, fs::Permissions::from_mode(0o440))?;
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
        let place = format!("{:x}", Sha256::digest(format!("http://127.0.0.1:{port}")));
        tx.execute(
            "INSERT INTO reader_sent(person,library,place) VALUES('p','gone',?)",
            [place],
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
        assert!(!body.contains(SECRET));
        assert_eq!(post(&host, "session:n-unknown").await?.0, 422);
        let mut stream = TcpStream::connect(host.addr).await?;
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
        let begun = std::time::Instant::now();
        host.stop().await?;
        assert!(begun.elapsed() < Duration::from_secs(5));
        for (line, owner, token) in seen.lock().unwrap().drain(..) {
            if line == "DELETE /v1/documents?library=gone" {
                erases += 1;
                continue;
            }
            assert!(line.contains(" /v1/translations"), "{line}");
            assert_eq!(token, format!("Bearer {SECRET}"));
            owners.insert(owner);
        }
    }
    assert_eq!(erases, 2, "at every start, for a week");
    assert_eq!(owners.len(), 1, "the same name after a restart");
    assert_eq!(owners.first().map(String::len), Some(64));
    Ok(())
}
