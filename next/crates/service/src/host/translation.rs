//! Local, credential-free OpenAI-compatible document translation. The release
//! selects a private socket. A page cannot supply a destination or a secret.
mod cache;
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
                move |Extension(c): Extension<Caller>, Json(q): Json<ReaderWrite>| async move {
                    update.page(person(c)?, Some(q), None).await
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
                    .write_with(|tx| cache::edit(tx, &self.settings, &owner, change, clear))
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
        let mut pending = Vec::new();
        let mut bytes = 0;
        let uncertain = self
            .db
            .read_with(|tx| {
                for b in &q.blocks {
                    match cache::lookup(tx, &owner, &v, b)? {
                        Some(Some(text)) => {
                            bytes += text.len();
                            ensure!(bytes <= 4 * 1024 * 1024, "reply limit");
                            out.results.push(item(b, text, None));
                        }
                        Some(None) if !lookup => return Ok(true),
                        _ => pending.push(b.clone()),
                    }
                }
                Ok(false)
            })
            .map_err(|_| Code::SERVICE_UNAVAILABLE)?;
        if lookup || pending.is_empty() && !uncertain {
            return answer(Code::OK, out);
        }
        if uncertain {
            return degraded(
                out,
                "unknown",
                "Translation outcome unknown. The request was not repeated.",
            );
        }
        if v.daily_tokens_used >= v.daily_token_budget {
            return degraded(out, "daily_budget", "Daily translation budget reached.");
        }
        let started = day();
        self.db
            .write_with(|tx| cache::reserve(tx, &owner, &v, &pending))
            .map_err(|_| Code::SERVICE_UNAVAILABLE)?;
        let Ok((texts, tokens)) = translate(&self.settings, &v.values, &pending).await else {
            return degraded(
                out,
                "unknown",
                "No confirmed translation. The request will not be repeated.",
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
    let client = reqwest::Client::builder()
        .no_proxy()
        .unix_socket(cfg.socket.clone())
        .timeout(Duration::from_secs(45))
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .build()?;
    let mut reply = client
        .post("http://localhost/v1/chat/completions")
        .header("content-type", "application/json")
        .body(body.to_string())
        .send()
        .await?;
    ensure!(reply.status().is_success(), "translation unavailable");
    let mut bytes = Vec::new();
    while let Some(chunk) = reply.chunk().await? {
        ensure!(bytes.len() + chunk.len() <= 512 * 1024, "reply limit");
        bytes.extend_from_slice(&chunk);
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> Result<(tempfile::TempDir, Local)> {
        let root = tempfile::tempdir()?;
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
        }
    }
    #[tokio::test]
    async fn uncertain_dispatch_is_not_repeated_or_cleared() -> Result<()> {
        let (_root, local) = setup()?;
        let request = Documents {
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
        assert_eq!(change("owner", edit.clone()).await.unwrap().2.0.revision, 1);
        assert_eq!(change("owner", edit.clone()).await.unwrap().2.0.revision, 1);
        assert_eq!(
            change(
                "owner",
                ReaderWrite {
                    operation: "different".into(),
                    ..edit
                }
            )
            .await
            .unwrap()
            .0,
            Code::CONFLICT
        );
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
            cache::reserve(tx, "a", &v, std::slice::from_ref(&b))?;
            let result = item(&b, "示例 MUST `example`".into(), None);
            cache::finish(tx, "a", &v, &[result], day(), 12)?;
            assert!(cache::lookup(tx, "a", &v, &b)?.flatten().is_some());
            assert!(cache::lookup(tx, "b", &v, &b)?.is_none());
            v.values.target_lang = "fr".into();
            assert!(cache::lookup(tx, "a", &v, &b)?.is_none());
            let (_, v) = cache::edit(tx, &local.settings, "a", None, Some("other".into()))?;
            assert_eq!(v.deleted_rows, Some(0));
            assert_eq!(v.daily_tokens_used, 12);
            let (_, now) = cache::edit(tx, &local.settings, "a", None, Some(v.route_hash))?;
            assert_eq!(now.deleted_rows, Some(1));
            Ok(())
        })
    }
}
