//! Local, credential-free OpenAI-compatible document translation. The release
//! selects a private socket. A page cannot supply a destination or a secret.
mod cache;
pub(crate) use cache::install as install_reader_schema;
mod prompt;
mod validator;
use super::now;
use crate::{http::Caller, preferences::*};
use anyhow::{Context, Result, ensure};
use axum::{
    Extension, Json, Router,
    http::{StatusCode as Code, header},
    routing::{delete, get, post},
};
use ledger::Journal;
use rusqlite::Transaction;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use std::{collections::BTreeMap, path::PathBuf, sync::Arc, time::Duration};
use tokio::sync::Mutex;
use validator::ValidationOutcome;

#[derive(Clone, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Settings {
    socket: PathBuf,
    model_name: String,
    daily_token_budget: u64,
}
impl Settings {
    pub(super) fn validate(&self) -> Result<()> {
        ensure!(
            self.socket.is_absolute()
                && self.socket.file_name().is_some()
                && (1..=100_000_000).contains(&self.daily_token_budget)
                && crate::id("model_name", &self.model_name).is_ok(),
            "invalid local translation route"
        );
        Ok(())
    }
}
#[derive(Clone)]
struct Local {
    settings: Settings,
    db: Journal,
    flight: Arc<Mutex<()>>,
}
fn person(c: Caller) -> Result<String, Code> {
    match c {
        Caller::Person { subject } => Ok(subject),
        _ => Err(Code::FORBIDDEN),
    }
}
fn digest(text: impl AsRef<[u8]>) -> String {
    format!("{:x}", Sha256::digest(text.as_ref()))
}

pub(super) fn routes(settings: Settings, db: Journal) -> Result<Router> {
    if db.needs_review() {
        return Ok(Router::new());
    }
    db.write_with(cache::install)?;
    let local = Local {
        db,
        settings,
        flight: Arc::default(),
    };
    let read = local.clone();
    let update = local.clone();
    let clear = local.clone();
    let lookup = local.clone();
    Ok(Router::new()
        .route(
            "/v1/settings/translation",
            get(move |Extension(c): Extension<Caller>| async move {
                read.page(person(c)?, None, None).await
            })
            .put(
                move |Extension(c): Extension<Caller>,
                      Extension(auth): Extension<signin::SignIn>,
                      headers: axum::http::HeaderMap,
                      Json(q): Json<ReaderWrite>| async move {
                    let owner = person(c)?;
                    let _guard = update.flight.try_lock().map_err(|_| Code::CONFLICT)?;
                    let (code, v) = tokio::task::spawn_blocking(move || {
                        auth.browser_edit(&headers, &owner, |recent| {
                            update.db.write_with(|tx| {
                                cache::edit(tx, &update.settings, &owner, Some(q), None, recent())
                            })
                        })
                    })
                    .await
                    .map_err(|_| Code::SERVICE_UNAVAILABLE)??
                    .map_err(|_| Code::SERVICE_UNAVAILABLE)?;
                    answer(code, v)
                },
            ),
        )
        .route(
            "/v1/translation/cache/{scope}",
            delete(
                move |Extension(c): Extension<Caller>,
                      axum::extract::Path(scope): axum::extract::Path<String>| async move {
                    clear.page(person(c)?, None, Some(scope)).await
                },
            ),
        )
        .route(
            "/v1/translation/cached",
            post(
                move |Extension(c): Extension<Caller>, Json(q): Json<Documents>| async move {
                    lookup.blocks(person(c)?, q, true).await
                },
            ),
        )
        .route(
            "/v1/translation/blocks",
            post(
                move |Extension(c): Extension<Caller>, Json(q): Json<Documents>| async move {
                    local.blocks(person(c)?, q, false).await
                },
            ),
        ))
}

type Answer<T> = Result<(Code, [(header::HeaderName, &'static str); 1], Json<T>), Code>;
fn answer<T>(status: Code, value: T) -> Answer<T> {
    Ok((status, [(header::CACHE_CONTROL, "no-store")], Json(value)))
}
fn day() -> u64 {
    now() / 86_400_000
}
impl Local {
    async fn page(
        self,
        owner: String,
        change: Option<ReaderWrite>,
        clear: Option<String>,
    ) -> Answer<ReaderView> {
        let _guard = if clear.is_some() || change.is_some() {
            Some(self.flight.try_lock().map_err(|_| Code::CONFLICT)?)
        } else {
            None
        };
        let (status, page) = tokio::task::spawn_blocking(move || {
            if clear.is_some() || change.is_some() {
                self.db
                    .write_with(|tx| cache::edit(tx, &self.settings, &owner, change, clear, false))
            } else {
                self.db
                    .read_with(|tx| Ok((Code::OK, cache::view(tx, &self.settings, &owner)?)))
            }
        })
        .await
        .map_err(|_| Code::SERVICE_UNAVAILABLE)?
        .map_err(|_| Code::SERVICE_UNAVAILABLE)?;
        answer(status, page)
    }

    async fn blocks(self, owner: String, q: Documents, lookup: bool) -> Answer<DocumentReply> {
        if lookup && q.retry.is_some() {
            return Err(Code::UNPROCESSABLE_ENTITY);
        }
        let mut ids = std::collections::BTreeSet::new();
        if q.blocks.len() > if lookup { 512 } else { 64 }
            || q.blocks
                .iter()
                .any(|b| !ids.insert(&b.id) || digest(&b.en_markdown) != b.block_hash)
        {
            return Err(Code::UNPROCESSABLE_ENTITY);
        }
        let _guard = if lookup {
            None
        } else {
            Some(
                tokio::time::timeout(Duration::from_secs(50), self.flight.lock())
                    .await
                    .map_err(|_| Code::SERVICE_UNAVAILABLE)?,
            )
        };
        let v = self
            .db
            .read_with(|tx| cache::view(tx, &self.settings, &owner))
            .map_err(|_| Code::SERVICE_UNAVAILABLE)?;
        let mut out = DocumentReply {
            provider_model: label(&v.values),
            degraded_reason: None,
            degraded_message: None,
            results: vec![],
        };
        if !v.values.enabled || v.values.target_lang != q.target_lang {
            return degraded(
                out,
                "disabled",
                "Check translation and the target language in Settings.",
            );
        }
        // What is already kept belongs to this session from now on too.
        if q.blocks.iter().any(|b| b.sessions.is_some())
            && !self
                .db
                .write_with(|tx| cache::link(tx, &owner, &v, &q.blocks))
                .map_err(|_| Code::SERVICE_UNAVAILABLE)?
        {
            return Err(Code::CONFLICT);
        }
        let mut pending = Vec::new();
        let mut bytes = 0;
        let mut uncertain = false;
        self.db
            .read_with(|tx| {
                for b in &q.blocks {
                    match cache::lookup(tx, &owner, &v, b)? {
                        Some(Some(text)) => {
                            bytes += text.len();
                            ensure!(bytes <= 4 * 1024 * 1024, "reply limit");
                            out.results.push(item(b, text, None));
                        }
                        Some(None) if q.retry.is_none() => {
                            uncertain = true;
                            if !lookup {
                                out.results.push(BlockResult {
                                    id: b.id.clone(),
                                    block_hash: b.block_hash.clone(),
                                    status: "failed".into(),
                                    translated_md: None,
                                    unverified_reason: Some(
                                        "Previous translation unconfirmed. Retry to send again."
                                            .into(),
                                    ),
                                });
                            }
                        }
                        _ => pending.push(b.clone()),
                    }
                }
                Ok(())
            })
            .map_err(|_| Code::SERVICE_UNAVAILABLE)?;
        if lookup || pending.is_empty() && !uncertain {
            return answer(Code::OK, out);
        }
        if pending.is_empty() {
            return degraded(
                out,
                "unknown",
                "Translation outcome unknown. Retry to send again.",
            );
        }
        if v.daily_tokens_used >= v.daily_token_budget {
            return degraded(
                out,
                "daily_budget_exceeded",
                "Daily translation budget reached.",
            );
        }
        let started = day();
        let reserved = self
            .db
            .write_with(|tx| cache::reserve(tx, &owner, &v, &pending, q.retry.as_deref()))
            .map_err(|_| Code::SERVICE_UNAVAILABLE)?;
        if !reserved {
            return degraded(
                out,
                "unknown",
                "This retry was already submitted. Retry again to make a new attempt.",
            );
        }
        let Ok((texts, tokens)) = translate(&self.settings, &v.values, &pending).await else {
            return degraded(
                out,
                "unknown",
                "No confirmed translation. Retry to send again.",
            );
        };
        let mut completed = Vec::new();
        for b in &pending {
            let Some(md) = texts.get(&b.id) else {
                return degraded(out, "unknown", "Incomplete translation response.");
            };
            let why = match validator::verify_translation(&b.en_markdown, md) {
                ValidationOutcome::Verified => None,
                ValidationOutcome::Unverified(_) => {
                    Some("Protected source fragments changed".to_owned())
                }
            };
            completed.push(item(b, md.clone(), why));
        }
        self.db
            .write_with(|tx| cache::finish(tx, &owner, &v, &completed, started, tokens))
            .map_err(|_| Code::SERVICE_UNAVAILABLE)?;
        out.results.extend(completed);
        answer(Code::OK, out)
    }
}

fn label(r: &Reader) -> String {
    format!("openai-compatible/{}:{}", r.model_name, r.reasoning_effort)
}
fn degraded(mut out: DocumentReply, reason: &str, message: &str) -> Answer<DocumentReply> {
    out.degraded_reason = Some(reason.into());
    out.degraded_message = Some(message.into());
    answer(Code::OK, out)
}
fn item(b: &BlockInput, text: String, why: Option<String>) -> BlockResult {
    BlockResult {
        id: b.id.clone(),
        block_hash: b.block_hash.clone(),
        status: if why.is_none() {
            "verified"
        } else {
            "unverified"
        }
        .into(),
        translated_md: Some(text),
        unverified_reason: why,
    }
}
async fn translate(
    cfg: &Settings,
    r: &Reader,
    blocks: &[BlockInput],
) -> Result<(BTreeMap<String, String>, u64)> {
    let body = json!({"model":cfg.model_name,"temperature":0,"response_format":{"type":"json_object"},
        "reasoning_effort":r.reasoning_effort,
        "messages":[{"role":"system","content":prompt::TRANSLATION_SYSTEM_PROMPT},
        {"role":"user","content":prompt::format_batch_prompt(&r.target_lang,blocks)}]});
    let bytes = tokio::time::timeout(
        Duration::from_secs(45),
        request(&cfg.socket, body.to_string()),
    )
    .await??;
    let data: Value = serde_json::from_slice(&bytes)?;
    let raw = data["choices"][0]["message"]["content"]
        .as_str()
        .context("missing result")?;
    let parsed: Value = serde_json::from_str(raw)?;
    let items = parsed["translations"]
        .as_array()
        .context("missing translations")?;
    let mut map = BTreeMap::new();
    for row in items {
        let id = row["id"].as_str().context("missing id")?;
        let text = row["translated_md"].as_str().context("missing text")?;
        ensure!(
            blocks.iter().any(|b| b.id == id)
                && !text.trim().is_empty()
                && text.len() <= 65536
                && map.insert(id.to_owned(), text.to_owned()).is_none(),
            "invalid translation"
        );
    }
    ensure!(map.len() == blocks.len(), "missing translation");
    let estimate = (body.to_string().len() + bytes.len()) as u64 / 3;
    let tokens = data["usage"]["total_tokens"]
        .as_u64()
        .filter(|n| (1..=100000000).contains(n))
        .unwrap_or(estimate.max(1));
    Ok((map, tokens))
}

// Use the checked connection itself. A path check followed by an independent
// HTTP client connection would race replacement of the listener.
async fn request(socket: &std::path::Path, body: String) -> Result<axum::body::Bytes> {
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    let uid = std::fs::metadata("/proc/self")?.uid();
    let dir = socket
        .parent()
        .context("missing directory")?
        .symlink_metadata()?;
    let meta = socket.symlink_metadata()?;
    ensure!(
        dir.is_dir()
            && dir.uid() == uid
            && dir.mode() & 0o022 == 0
            && meta.file_type().is_socket()
            && meta.uid() == uid
            && meta.mode() & 0o077 == 0,
        "private translator required"
    );
    let stream = tokio::net::UnixStream::connect(socket).await?;
    ensure!(stream.peer_cred()?.uid() == uid, "wrong translator owner");
    let io = hyper_util::rt::TokioIo::new(stream);
    let (mut sender, connection) = hyper::client::conn::http1::handshake(io).await?;
    let req = hyper::Request::post("/v1/chat/completions")
        .header("host", "localhost")
        .header("connection", "close")
        .header("content-type", "application/json")
        .body(axum::body::Body::from(body))?;
    // Drive the connection only while this request is alive.
    let exchange = async {
        let reply = sender.send_request(req).await?;
        ensure!(reply.status().is_success(), "translation unavailable");
        Ok(axum::body::to_bytes(axum::body::Body::new(reply.into_body()), 512 * 1024).await?)
    };
    tokio::pin!(exchange);
    tokio::select! {
        result=&mut exchange=>result,
        done=connection=>{ done?; exchange.await }
    }
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn retry_needs_a_new_person_action_and_never_stalls_other_blocks() -> Result<()> {
        use std::os::unix::fs::PermissionsExt;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let (_root, local) = setup()?;
        local.db.write_with(|tx| {
            let mut v = cache::view(tx, &local.settings, "owner")?;
            v.values.enabled = true;
            tx.execute(
                "INSERT INTO reader_settings VALUES(?,1,?)",
                (&v.dataset, serde_json::to_vec(&v.values)?),
            )?;
            Ok(())
        })?;
        let request = |blocks, retry: Option<&str>| -> Documents {
            let mut q = json!({"target_lang":"zh-CN","blocks":blocks});
            if let Some(id) = retry {
                q["retry"] = json!(id);
            }
            serde_json::from_value(q).unwrap()
        };
        let call = |blocks: Vec<BlockInput>, retry| {
            local
                .clone()
                .blocks("owner".into(), request(blocks, retry), false)
        };
        let listener = tokio::net::UnixListener::bind(&local.settings.socket)?;
        std::fs::set_permissions(
            &local.settings.socket,
            std::fs::Permissions::from_mode(0o600),
        )?;
        let listener = &listener;
        let serve = |expected: &'static str, ok: bool| async move {
            let (mut stream, _) =
                tokio::time::timeout(Duration::from_secs(2), listener.accept()).await??;
            let mut buf = [0; 8192];
            let mut n = 0;
            loop {
                let read = stream.read(&mut buf[n..]).await?;
                ensure!(read > 0, "missing request");
                n += read;
                if let Some(i) = buf[..n].windows(4).position(|w| w == b"\r\n\r\n")
                    && let Ok(body) = serde_json::from_slice::<Value>(&buf[i + 4..n])
                {
                    let prompt = body["messages"][1]["content"].as_str().unwrap();
                    assert!(prompt.contains(expected));
                    if expected == "b2" {
                        assert!(!prompt.contains("example"));
                    }
                    break;
                }
            }
            if ok {
                let content = json!({"translations":[{"id":expected,"translated_md":if expected=="b2" {"第二"} else {"示例 MUST `example`"}}]});
                let body=json!({"usage":{"total_tokens":2},"choices":[{"message":{"content":content.to_string()}}]}).to_string();
                stream
                    .write_all(
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            body.len(),
                            body
                        )
                        .as_bytes(),
                    )
                    .await?;
            }
            Ok::<_, anyhow::Error>(())
        };
        let (first, served) = tokio::join!(call(vec![block()], None), serve("b1", false));
        served?;
        assert_eq!(
            first.unwrap().2.0.degraded_reason.as_deref(),
            Some("unknown")
        );
        let other = BlockInput {
            id: "b2".into(),
            en_markdown: "Another".into(),
            block_hash: digest("Another"),
            sessions: None,
        };
        let (mixed, served) = tokio::join!(call(vec![block(), other], None), serve("b2", true));
        served?;
        assert!(
            mixed
                .unwrap()
                .2
                .0
                .results
                .iter()
                .any(|r| r.id == "b2" && r.status == "verified")
        );
        let (retry, served) =
            tokio::join!(call(vec![block()], Some("retry-1")), serve("b1", false));
        served?;
        assert_eq!(
            retry.unwrap().2.0.degraded_reason.as_deref(),
            Some("unknown")
        );
        for op in [None, Some("retry-1")] {
            let response = tokio::time::timeout(Duration::from_secs(1), call(vec![block()], op))
                .await?
                .unwrap()
                .2
                .0;
            assert_eq!(response.degraded_reason.as_deref(), Some("unknown"));
        }
        assert!(
            tokio::time::timeout(Duration::from_millis(20), listener.accept())
                .await
                .is_err()
        );
        let (second, served) =
            tokio::join!(call(vec![block()], Some("retry-2")), serve("b1", true));
        served?;
        assert_eq!(second.unwrap().2.0.results[0].status, "verified");
        assert_eq!(
            call(vec![block()], None).await.unwrap().2.0.results[0].status,
            "verified"
        );
        Ok(())
    }
    #[tokio::test]
    async fn public_translation_socket_gets_no_connection() -> Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let (_root, local) = setup()?;
        let listener = tokio::net::UnixListener::bind(&local.settings.socket)?;
        std::fs::set_permissions(
            &local.settings.socket,
            std::fs::Permissions::from_mode(0o666),
        )?;
        let v = local
            .db
            .read_with(|tx| cache::view(tx, &local.settings, "owner"))?;
        let blocks = [block()];
        tokio::select! {
            r=translate(&local.settings,&v.values,&blocks)=>assert!(r.is_err()),
            _=listener.accept()=>panic!("connected to public socket"),
        }
        Ok(())
    }
    use super::*;

    fn setup() -> Result<(tempfile::TempDir, Local)> {
        let root = tempfile::tempdir()?;
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700))?;
        let db = Journal::create(&root.path().join("data"), &root.path().join("witness"))?;
        db.write_with(cache::install)?;
        let settings = Settings {
            socket: root.path().join("translator"),
            model_name: "fixture".into(),
            daily_token_budget: 100,
        };
        settings.validate()?;
        Ok((
            root,
            Local {
                settings,
                db,
                flight: Arc::default(),
            },
        ))
    }
    fn block() -> BlockInput {
        let text = "A MUST keep `example`";
        BlockInput {
            id: "b1".into(),
            block_hash: digest(text),
            en_markdown: text.into(),
            sessions: None,
        }
    }
    fn from(session: &str, text: &str) -> BlockInput {
        BlockInput {
            id: "b1".into(),
            block_hash: digest(text),
            en_markdown: text.into(),
            sessions: Some(vec![session.into()]),
        }
    }
    /// Reads one request, waits for the word, and then translates.
    async fn late(
        listener: &tokio::net::UnixListener,
        go: tokio::sync::oneshot::Receiver<()>,
    ) -> Result<()> {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let (mut stream, _) = listener.accept().await?;
        ensure!(stream.read(&mut [0; 8192]).await? > 0, "missing request");
        go.await?;
        let content = json!({"translations":[{"id":"b1","translated_md":"第二"}]}).to_string();
        let body = json!({"usage":{"total_tokens":2},"choices":[{"message":{"content":content}}]})
            .to_string();
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        Ok(stream.write_all((head + &body).as_bytes()).await?)
    }
    #[tokio::test]
    async fn an_answer_after_the_deletion_of_its_session_is_not_stored() -> Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let (_root, mut local) = setup()?;
        let shelf = crate::join::Shelf::new()?;
        for s in ["a", "b"] {
            shelf.add(s, &json!([]), &json!([]))?;
        }
        local.db = shelf.db();
        local.db.write_with(|tx| {
            let mut view = cache::view(tx, &local.settings, "owner")?;
            view.values.enabled = true;
            tx.execute(
                "INSERT INTO reader_settings VALUES(?,1,?)",
                (&view.dataset, serde_json::to_vec(&view.values)?),
            )?;
            Ok(())
        })?;
        let listener = tokio::net::UnixListener::bind(&local.settings.socket)?;
        std::fs::set_permissions(
            &local.settings.socket,
            std::fs::Permissions::from_mode(0o600),
        )?;
        let call = |block: BlockInput, cached| {
            let q = Documents {
                retry: None,
                target_lang: "zh-CN".into(),
                blocks: vec![block],
            };
            local.clone().blocks("owner".into(), q, cached)
        };
        let rows =
            || shelf.texts("SELECT owner||' '||coalesce(text,'-') FROM reader_cache ORDER BY 1");
        // Both sessions have this text. It stays with the second one.
        let (go, wait) = tokio::sync::oneshot::channel();
        go.send(()).expect("waits");
        let (first, served) = tokio::join!(call(from("a", "Shared"), false), late(&listener, wait));
        served?;
        assert_eq!(first.unwrap().2.0.results[0].status, "verified");
        assert_eq!(
            call(from("b", "Shared"), true)
                .await
                .unwrap()
                .2
                .0
                .results
                .len(),
            1
        );

        let (go, wait) = tokio::sync::oneshot::channel();
        let delete = async {
            while rows()?.len() < 2 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            assert_eq!(rows()?, ["owner -", "owner 第二"]);
            shelf.erase(&["a"])?;
            assert_eq!(rows()?, ["owner 第二"]);
            go.send(()).expect("waits");
            anyhow::Ok(())
        };
        let (_, served, deleted) = tokio::join!(
            call(from("a", "Second"), false),
            late(&listener, wait),
            delete
        );
        served?;
        deleted?;
        assert_eq!(rows()?, ["owner 第二"]);
        // Nothing more is asked for the deleted session, nor for a stranger's.
        for cached in [true, false] {
            let refused = call(from("a", "Second"), cached).await;
            assert_eq!(refused.err(), Some(Code::CONFLICT));
        }
        shelf.erase(&["b"])?;
        assert!(rows()?.is_empty());
        assert!(
            shelf
                .texts("SELECT session FROM reader_sources")?
                .is_empty()
        );
        Ok(())
    }
    #[tokio::test]
    async fn uncertain_dispatch_is_not_repeated_or_cleared() -> Result<()> {
        let (_root, local) = setup()?;
        let request = Documents {
            retry: None,
            target_lang: "zh-CN".into(),
            blocks: vec![block()],
        };
        let call = |cached| {
            local
                .clone()
                .blocks("owner".into(), request.clone(), cached)
        };
        assert_eq!(
            call(false).await.unwrap().2.0.degraded_reason.as_deref(),
            Some("disabled")
        );
        let v = local
            .db
            .read_with(|tx| cache::view(tx, &local.settings, "owner"))?;
        let edit = ReaderWrite {
            dataset: v.dataset,
            operation: "first".into(),
            expected_revision: 0,
            values: Reader {
                enabled: true,
                ..v.values
            },
        };
        let change = |owner: &str, q| local.clone().page(owner.into(), Some(q), None);
        assert_eq!(
            change("other", edit.clone()).await.unwrap().0,
            Code::UNPROCESSABLE_ENTITY
        );
        assert_eq!(
            change("owner", edit.clone()).await.unwrap().0,
            Code::PRECONDITION_REQUIRED
        );
        let mut narrowing = edit.clone();
        narrowing.values.enabled = false;
        assert_eq!(
            change("owner", narrowing.clone())
                .await
                .unwrap()
                .2
                .0
                .revision,
            1
        );
        assert_eq!(change("owner", narrowing).await.unwrap().2.0.revision, 1);
        assert_eq!(
            change(
                "owner",
                ReaderWrite {
                    operation: "different".into(),
                    ..edit.clone()
                }
            )
            .await
            .unwrap()
            .0,
            Code::CONFLICT
        );
        let mut fresh = edit;
        fresh.operation = "enable".into();
        fresh.expected_revision = 1;
        local.db.write_with(|tx| {
            assert_eq!(
                cache::edit(tx, &local.settings, "owner", Some(fresh), None, true)?.0,
                Code::OK
            );
            Ok(())
        })?;
        assert!(call(true).await.unwrap().2.0.results.is_empty());
        assert_eq!(
            call(false).await.unwrap().2.0.degraded_reason.as_deref(),
            Some("unknown")
        );
        assert_eq!(
            local
                .clone()
                .page("owner".into(), None, Some("all".into()))
                .await
                .unwrap()
                .2
                .0
                .deleted_rows,
            Some(0)
        );
        let socket = tokio::net::UnixListener::bind(&local.settings.socket)?;
        assert_eq!(
            call(false).await.unwrap().2.0.degraded_reason.as_deref(),
            Some("unknown")
        );
        assert!(
            tokio::time::timeout(Duration::from_millis(10), socket.accept())
                .await
                .is_err()
        );
        assert!(
            person(Caller::AgentSession {
                session: "n-1".into()
            })
            .is_err()
        );
        Ok(())
    }
    #[tokio::test]
    async fn enabled_document_uses_one_private_flight_and_can_be_disabled() -> Result<()> {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let (_root, local) = setup()?;
        let mut view = local
            .db
            .read_with(|tx| cache::view(tx, &local.settings, "owner"))?;
        view.values.enabled = true;
        local.db.write_with(|tx| {
            tx.execute(
                "INSERT INTO reader_settings VALUES(?,1,?)",
                (&view.dataset, serde_json::to_vec(&view.values)?),
            )?;
            Ok(())
        })?;
        let listener = tokio::net::UnixListener::bind(&local.settings.socket)?;
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(
            &local.settings.socket,
            std::fs::Permissions::from_mode(0o600),
        )?;
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await?;
            let mut data = [0; 8192];
            let mut n = 0;
            loop {
                let read = stream.read(&mut data[n..]).await?;
                ensure!(read > 0, "missing request");
                n += read;
                if let Some(i) = data[..n].windows(4).position(|w| w == b"\r\n\r\n")
                    && let Ok(v) = serde_json::from_slice::<Value>(&data[i + 4..n])
                {
                    let headers = std::str::from_utf8(&data[..i])?.to_lowercase();
                    assert!(headers.starts_with("post /v1/chat/completions "));
                    assert!(!headers.contains("authorization:"));
                    assert_eq!(v["model"], "fixture");
                    break;
                }
            }
            let content =
                json!({"translations":[{"id":"b1","translated_md":"示例 MUST `example`"}]});
            let body=json!({"usage":{"total_tokens":100},"choices":[{"message":{"content":content.to_string()}}]}).to_string();
            stream
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    )
                    .as_bytes(),
                )
                .await?;
            Ok::<_, anyhow::Error>(())
        });
        let read = || {
            local.clone().blocks(
                "owner".into(),
                Documents {
                    retry: None,
                    target_lang: "zh-CN".into(),
                    blocks: vec![block()],
                },
                false,
            )
        };
        let (first, second) = tokio::join!(read(), read());
        server.await??;
        let data = first.unwrap().2.0;
        assert_eq!(data.results[0].status, "verified");
        assert_eq!(second.unwrap().2.0, data);
        let edit = ReaderWrite {
            dataset: view.dataset,
            operation: "off".into(),
            expected_revision: 1,
            values: Reader {
                enabled: false,
                ..view.values
            },
        };
        let after = local
            .clone()
            .page("owner".into(), Some(edit), None)
            .await
            .unwrap()
            .2
            .0;
        assert_eq!(after.daily_tokens_used, 100);
        assert!(!after.values.enabled);
        assert_eq!(
            read().await.unwrap().2.0.degraded_reason.as_deref(),
            Some("disabled")
        );
        Ok(())
    }

    #[test]
    fn protected_fragments_and_private_cache_keys() -> Result<()> {
        let (_root, local) = setup()?;
        let b = block();
        assert!(matches!(
            validator::verify_translation(&b.en_markdown, "示例 MUST NOT `example`"),
            ValidationOutcome::Unverified(_)
        ));
        local.db.write_with(|tx| {
            let mut v = cache::view(tx, &local.settings, "a")?;
            cache::reserve(tx, "a", &v, std::slice::from_ref(&b), None)?;
            let result = item(&b, "示例 MUST `example`".into(), None);
            cache::finish(tx, "a", &v, &[result], day(), 12)?;
            assert!(cache::lookup(tx, "a", &v, &b)?.flatten().is_some());
            assert!(cache::lookup(tx, "b", &v, &b)?.is_none());
            v.values.target_lang = "fr".into();
            assert!(cache::lookup(tx, "a", &v, &b)?.is_none());
            let (_, v) = cache::edit(tx, &local.settings, "a", None, Some("other".into()), false)?;
            assert_eq!(v.deleted_rows, Some(0));
            assert_eq!(v.daily_tokens_used, 12);
            let (_, now) = cache::edit(tx, &local.settings, "a", None, Some(v.route_hash), false)?;
            assert_eq!(now.deleted_rows, Some(1));
            Ok(())
        })
    }
}
