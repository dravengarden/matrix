//! Block reader from 42ff7c8ff4. Only the Machine holding the named account
//! replica can run the signed, refresh-free collector. No HTTP translator.
mod cache;
pub(super) mod portable;
#[cfg(test)]
mod tests;
mod validator;
use super::now;
use crate::http::Caller;
use crate::preferences::{
    BlockInput, BlockReader as Reader, BlockReaderView as ReaderView,
    BlockReaderWrite as ReaderWrite, BlockResult, DocumentReply, Documents,
};
use anyhow::{Result, ensure};
use axum::{
    Extension, Json, Router,
    http::{StatusCode as Code, header},
    routing::{delete, get, post},
};
pub(crate) use cache::install;
use ledger::Journal;
use portable::Settings;
use rusqlite::Transaction;

use sha2::{Digest as _, Sha256};
use std::{collections::BTreeMap, sync::Arc, time::Duration};
use tokio::sync::Mutex;
use validator::ValidationOutcome;

#[derive(Clone)]
struct Local {
    settings: Settings,
    db: Journal,
    flight: Arc<Mutex<()>>,
}
fn person(c: Caller, settings: &Settings) -> Result<String, Code> {
    match c {
        Caller::Person { subject } if subject == settings.owner => Ok(subject),
        _ => Err(Code::FORBIDDEN),
    }
}
fn digest(text: impl AsRef<[u8]>) -> String {
    format!("{:x}", Sha256::digest(text.as_ref()))
}

pub(super) fn routes(binding: Option<Settings>, db: Journal) -> Result<Option<Router>> {
    let Some(settings) = binding else {
        return Ok(None);
    };
    ensure!(
        !settings.account_id.is_default() && !settings.owner.is_empty(),
        "named account required"
    );
    if db.needs_review() {
        return Ok(None);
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
    Ok(Some(Router::new()
        .route(
            "/v1/settings/translation-blocks",
            get(move |Extension(c): Extension<Caller>| async move {
                read.page(person(c, &read.settings)?, None, None).await
            })
            .put(
                move |Extension(c): Extension<Caller>,
                      Extension(auth): Extension<signin::SignIn>,
                      headers: axum::http::HeaderMap,
                      Json(q): Json<ReaderWrite>| async move {
                    let owner = person(c, &update.settings)?;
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
                    clear.page(person(c, &clear.settings)?, None, Some(scope)).await
                },
            ),
        )
        .route(
            "/v1/translation/cached",
            post(
                move |Extension(c): Extension<Caller>, Json(q): Json<Documents>| async move {
                    lookup.blocks(person(c, &lookup.settings)?, q, true).await
                },
            ),
        )
        .route(
            "/v1/translation/blocks",
            post(
                move |Extension(c): Extension<Caller>, Json(q): Json<Documents>| async move {
                    let owner = person(c, &local.settings)?;
                    // Losing the browser does not drop the account lock and lose the reply.
                    tokio::spawn(async move { local.blocks(owner, q, false).await })
                        .await.map_err(|_| Code::SERVICE_UNAVAILABLE)?
                },
            ),
        )))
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
        &self,
        owner: String,
        change: Option<ReaderWrite>,
        clear: Option<String>,
    ) -> Answer<ReaderView> {
        let _guard = if clear.is_some() || change.is_some() {
            Some(self.flight.try_lock().map_err(|_| Code::CONFLICT)?)
        } else {
            None
        };
        let this = self.clone();
        let (status, page) = tokio::task::spawn_blocking(move || {
            if clear.is_some() || change.is_some() {
                this.db
                    .write_with(|tx| cache::edit(tx, &this.settings, &owner, change, clear, false))
            } else {
                this.db
                    .read_with(|tx| Ok((Code::OK, cache::view(tx, &this.settings, &owner)?)))
            }
        })
        .await
        .map_err(|_| Code::SERVICE_UNAVAILABLE)?
        .map_err(|_| Code::SERVICE_UNAVAILABLE)?;
        answer(status, page)
    }

    async fn blocks(&self, owner: String, q: Documents, lookup: bool) -> Answer<DocumentReply> {
        if lookup && q.retry.is_some() {
            return Err(Code::UNPROCESSABLE_ENTITY);
        }
        let mut ids = std::collections::BTreeSet::new();
        if q.blocks.is_empty()
            || q.blocks.iter().map(|b| b.en_markdown.len()).sum::<usize>() > 256 * 1024
            || q.blocks.len() > if lookup { 512 } else { 64 }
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
            if lookup {
                return answer(Code::OK, out);
            }
            return degraded(
                out,
                &q.blocks,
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
                            if !lookup {
                                out.results.push(BlockResult {
                                    id: b.id.clone(),
                                    block_hash: b.block_hash.clone(),
                                    status: "failed".into(),
                                    failure_code: Some("upstream".into()),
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
        if lookup || pending.is_empty() {
            return answer(Code::OK, out);
        }
        if v.daily_tokens_used >= v.daily_token_budget {
            return degraded(
                out,
                &pending,
                "daily_budget_exceeded",
                "Daily document translation token budget reached.",
            );
        }
        if pending
            .iter()
            .any(|b| b.sessions.as_ref().is_none_or(|s| s.is_empty()))
        {
            return Err(Code::CONFLICT);
        }
        let started = day();
        let reserved = self
            .db
            .write_with(|tx| cache::reserve(tx, &owner, &v, &pending, q.retry.as_deref()))
            .map_err(|_| Code::SERVICE_UNAVAILABLE)?;
        let Some(fresh) = reserved else {
            return degraded(
                out,
                &pending,
                "unknown",
                "This retry was already submitted. Retry again to make a new attempt.",
            );
        };
        let (texts, tokens) = match self.settings.translate(&v.values, &pending).await {
            Ok(result) => result,
            Err(portable::Failure::NotStarted(reason, message)) => {
                self.db
                    .write_with(|tx| cache::not_started(tx, &owner, &fresh))
                    .map_err(|_| Code::SERVICE_UNAVAILABLE)?;
                return degraded(out, &pending, reason, &message);
            }
            Err(portable::Failure::Unconfirmed(reason, message)) => {
                return degraded(out, &pending, reason, &message);
            }
        };
        let mut completed = Vec::new();
        for b in &pending {
            let Some(md) = texts.get(&b.id) else {
                completed.push(BlockResult {
                    id: b.id.clone(),
                    block_hash: b.block_hash.clone(),
                    status: "failed".into(),
                    translated_md: None,
                    unverified_reason: Some("provider omitted block from response".into()),
                    failure_code: Some("upstream".into()),
                });
                continue;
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
            .write_with(|tx| cache::finish(tx, &owner, &v, &pending, &completed, started, tokens))
            .map_err(|_| Code::SERVICE_UNAVAILABLE)?;
        out.results.extend(completed);
        answer(Code::OK, out)
    }
}

fn effort(r: &Reader) -> &str {
    if r.reasoning_effort == "none" {
        "low"
    } else {
        &r.reasoning_effort
    }
}
fn label(r: &Reader) -> String {
    format!("codex/{}:{}", r.model_name, effort(r))
}
fn degraded(
    mut out: DocumentReply,
    pending: &[BlockInput],
    reason: &str,
    message: &str,
) -> Answer<DocumentReply> {
    let message = message
        .chars()
        .scan(0, |n, c| {
            *n += c.len_utf8();
            (*n <= 256).then_some(c)
        })
        .collect::<String>();
    out.results.extend(pending.iter().map(|b| {
        BlockResult {
            id: b.id.clone(),
            block_hash: b.block_hash.clone(),
            status: "failed".into(),
            failure_code: Some(
                if reason == "unknown" {
                    "upstream"
                } else {
                    reason
                }
                .into(),
            ),
            translated_md: None,
            unverified_reason: Some(message.clone()),
        }
    }));
    if !matches!(reason, "unknown" | "upstream") {
        out.degraded_reason = Some(reason.into());
        out.degraded_message = Some(message);
    }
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
        failure_code: None,
        unverified_reason: why,
    }
}
