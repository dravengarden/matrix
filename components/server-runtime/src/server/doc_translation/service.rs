//! Controller document translation orchestrator: persistent cache lookup,
//! single-flight coalescing per (owner, account, Machine choice, `cache_key`),
//! per-account concurrency caps, daily UTC token budgets, detached in-flight
//! completion (queued-only cancellation), and deterministic RFC 2119
//! post-validation. The Codex route runs on a Machine through
//! [`CodexDispatch`]; this module never touches a credential.

use chrono::Utc;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::sync::{Semaphore, watch};

use crate::store::Store;
use crate::store::doc_translation_cache::{
    DEFAULT_MAX_BYTES, DEFAULT_MAX_ROWS, DEFAULT_TOUCH_MIN_AGE_MS, DocTranslationCacheEntry,
};

use super::openai_compat::translate_via_openai_compat;
use super::route::{PROMPT_VER, RouteIdentity};
use super::validator::{ValidationOutcome, verify_translation};

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct BlockInput {
    pub id: String,
    pub block_hash: String,
    pub en_markdown: String,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BlockStatus {
    Verified,
    Unverified,
    Failed,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct BlockResult {
    pub id: String,
    pub block_hash: String,
    pub status: BlockStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub translated_md: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unverified_reason: Option<String>,
    /// A failed block's closed reason: a degraded code, or `upstream`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure_code: Option<String>,
    pub cached: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct TranslateBatchResponse {
    pub provider_model: String,
    pub route_hash: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub degraded_reason: Option<String>,
    /// The degraded reason's message (names the account where it applies).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub degraded_message: Option<String>,
    /// The resolved translation account (Codex route).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account_label: Option<String>,
    pub budget_remaining: i64,
    pub results: Vec<BlockResult>,
}

#[derive(Clone, Debug)]
pub struct UpstreamBatchResult {
    pub translations: HashMap<String, String>,
    pub tokens_used: i64,
    /// The Machine that ran the batch (Codex route).
    pub machine_id: Option<String>,
}

/// Why a block was not translated. Every variant but `Upstream` is a closed
/// degraded reason that stops automatic dispatch in the reader.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TranslateError {
    /// The named Codex account's credential expired or was signed out; the
    /// account label is named in the message.
    SignInRequired(String),
    /// Disabled, revoking, blocked, removed, another owner's or not Codex.
    AccountUnavailable,
    /// No Machine speaks protocol 75 with a translating Codex release.
    MachineUpdateRequired,
    /// The (pinned) Machine is offline.
    MachineUnavailable,
    /// Host runtime policy refuses Codex on the (pinned) Machine.
    MachineNotAllowed,
    MissingApiKey(String),
    /// An OpenAI-compatible endpoint rejected its API key (HTTP 401).
    InvalidApiKey(String),
    DailyBudgetExceeded,
    Upstream(String),
}

impl TranslateError {
    pub fn degraded_code(&self) -> Option<&'static str> {
        match self {
            Self::SignInRequired(_) => Some("sign_in_required"),
            Self::AccountUnavailable => Some("account_unavailable"),
            Self::MachineUpdateRequired => Some("machine_update_required"),
            Self::MachineUnavailable => Some("machine_unavailable"),
            Self::MachineNotAllowed => Some("machine_not_allowed"),
            Self::MissingApiKey(_) => Some("missing_api_key"),
            Self::InvalidApiKey(_) => Some("invalid_api_key"),
            Self::DailyBudgetExceeded => Some("daily_budget_exceeded"),
            Self::Upstream(_) => None,
        }
    }

    /// The block's closed failure reason.
    pub fn failure_code(&self) -> &'static str {
        self.degraded_code().unwrap_or("upstream")
    }

    pub fn message(&self) -> String {
        match self {
            Self::SignInRequired(label) => {
                format!("Codex account “{label}” must sign in again before it can translate")
            }
            Self::AccountUnavailable => {
                "The translation account is unavailable; choose a Codex account in Settings"
                    .to_owned()
            }
            Self::MachineUpdateRequired => {
                "No Machine can translate yet; update the Machine and its Codex Plugin".to_owned()
            }
            Self::MachineUnavailable => "The translation Machine is offline".to_owned(),
            Self::MachineNotAllowed => {
                "Host policy does not allow Codex on the translation Machine".to_owned()
            }
            Self::MissingApiKey(provider) => {
                format!("No API key configured for translation provider `{provider}`")
            }
            Self::InvalidApiKey(provider) => {
                format!("The API key for translation provider `{provider}` was rejected")
            }
            Self::DailyBudgetExceeded => {
                "Daily document translation token budget reached".to_owned()
            }
            Self::Upstream(msg) => msg.clone(),
        }
    }
}

/// Runs a Codex batch on a Machine in the resolved account's replica scope.
pub trait CodexDispatch: Send + Sync {
    fn translate(
        &self,
        route: &RouteIdentity,
        target_lang: &str,
        blocks: Vec<BlockInput>,
    ) -> UpstreamBoxFuture;
}

/// Who a request translates for and with which account: the single-flight
/// partition, the budget bucket and (Codex) the Machine dispatch. Resolved
/// before any single-flight lookup.
#[derive(Clone)]
pub struct FlightScope {
    pub owner: String,
    /// The resolved account (Codex route).
    pub account_id: Option<String>,
    pub account_label: Option<String>,
    /// The pinned Machine, or `auto`.
    pub machine: String,
    /// The daily budget and concurrency bucket.
    pub bucket: String,
    /// A request-time refusal (unresolved account): uncached blocks fail with
    /// it; verified cache hits are still served.
    pub refusal: Option<TranslateError>,
    pub codex: Option<Arc<dyn CodexDispatch>>,
}

impl FlightScope {
    /// An API-key route: the provider and endpoint are the bucket.
    pub fn api(owner: &str, route: &RouteIdentity) -> Self {
        Self {
            owner: owner.to_owned(),
            account_id: None,
            account_label: None,
            machine: "auto".to_owned(),
            bucket: route.account_bucket(),
            refusal: None,
            codex: None,
        }
    }

    /// The single-flight key: one owner's or account's flight (and its
    /// failure) is never shared with another.
    pub fn inflight_key(&self, cache_key: &str) -> String {
        format!(
            "{}\0{}\0{}\0{cache_key}",
            self.owner,
            self.account_id.as_deref().unwrap_or(""),
            self.machine
        )
    }
}

/// The Codex budget bucket: per named account.
pub fn codex_account_bucket(account_id: &str) -> String {
    format!("codex:account:{account_id}")
}

pub type UpstreamBoxFuture =
    Pin<Box<dyn Future<Output = Result<UpstreamBatchResult, TranslateError>> + Send>>;

/// One upstream batch.
pub struct UpstreamJob {
    pub route: RouteIdentity,
    pub target_lang: String,
    pub blocks: Vec<BlockInput>,
    pub codex: Option<Arc<dyn CodexDispatch>>,
}

pub trait UpstreamTranslator: Send + Sync {
    fn translate(&self, job: UpstreamJob) -> UpstreamBoxFuture;
}

pub struct LiveUpstreamTranslator;

impl UpstreamTranslator for LiveUpstreamTranslator {
    fn translate(&self, job: UpstreamJob) -> UpstreamBoxFuture {
        let UpstreamJob {
            route,
            target_lang,
            blocks,
            codex,
        } = job;
        if route.provider_kind == "codex" {
            // Only ever on a Machine; there is no Controller-side fallback.
            return match codex {
                Some(dispatch) => dispatch.translate(&route, &target_lang, blocks),
                None => Box::pin(async { Err(TranslateError::AccountUnavailable) }),
            };
        }
        Box::pin(async move { translate_via_openai_compat(&route, &target_lang, &blocks).await })
    }
}

#[derive(Default)]
struct DailyUsage {
    utc_day: i64,
    tokens_used: i64,
}

struct AccountLimitState {
    capacity: usize,
    semaphore: Arc<Semaphore>,
}

/// Measuring the whole cache is the costly part of a trim, and a batch adds
/// at most 64 rows, so only every this many cache writes trims it.
const TRIM_EVERY_WRITES: u64 = 32;

/// Run `work` unless the Controller shuts down first. Eviction may stop
/// between any two of its deletes: each is a transaction of its own.
pub(super) async fn until_shutdown<T>(
    mut shutdown: watch::Receiver<bool>,
    work: impl Future<Output = T>,
) -> Option<T> {
    let stopped = async {
        if shutdown.wait_for(|stop| *stop).await.is_err() {
            // The sender is gone without a shutdown (as in tests).
            std::future::pending::<()>().await;
        }
    };
    tokio::select! {
        biased;
        () = stopped => None,
        done = work => Some(done),
    }
}

type InflightOutcome = Result<BlockResult, TranslateError>;

pub struct TranslationCoordinator {
    upstream: Arc<dyn UpstreamTranslator>,
    inflight: Mutex<HashMap<String, watch::Receiver<Option<InflightOutcome>>>>,
    limiters: Mutex<HashMap<String, AccountLimitState>>,
    usage: Mutex<HashMap<String, DailyUsage>>,
    /// The Machine of each bucket's last batch.
    last_machine: Mutex<HashMap<String, String>>,
    cache_writes: AtomicU64,
    shutdown: watch::Receiver<bool>,
}

impl Default for TranslationCoordinator {
    fn default() -> Self {
        Self::with_upstream(Arc::new(LiveUpstreamTranslator))
    }
}

impl TranslationCoordinator {
    pub fn with_upstream(upstream: Arc<dyn UpstreamTranslator>) -> Self {
        Self {
            upstream,
            inflight: Mutex::new(HashMap::new()),
            limiters: Mutex::new(HashMap::new()),
            usage: Mutex::new(HashMap::new()),
            last_machine: Mutex::new(HashMap::new()),
            cache_writes: AtomicU64::new(0),
            shutdown: watch::channel(false).1,
        }
    }

    /// Stop background cache work when the Controller shuts down.
    #[must_use]
    pub fn stopping_with(mut self, shutdown: watch::Receiver<bool>) -> Self {
        self.shutdown = shutdown;
        self
    }

    /// The Machine that ran the bucket's last batch.
    pub fn last_machine(&self, account_bucket: &str) -> Option<String> {
        self.last_machine.lock().get(account_bucket).cloned()
    }

    pub fn daily_tokens_used(&self, account_bucket: &str) -> i64 {
        let day = current_utc_day();
        let guard = self.usage.lock();
        guard
            .get(account_bucket)
            .filter(|u| u.utc_day == day)
            .map(|u| u.tokens_used)
            .unwrap_or(0)
    }

    fn record_tokens(&self, account_bucket: &str, tokens: i64) {
        if tokens <= 0 {
            return;
        }
        let day = current_utc_day();
        let mut guard = self.usage.lock();
        let entry = guard.entry(account_bucket.to_owned()).or_default();
        if entry.utc_day != day {
            entry.utc_day = day;
            entry.tokens_used = 0;
        }
        entry.tokens_used = entry.tokens_used.saturating_add(tokens);
    }

    fn semaphore_for(&self, account_bucket: &str, max_concurrency: usize) -> Arc<Semaphore> {
        let cap = max_concurrency.clamp(1, 8);
        let mut guard = self.limiters.lock();
        let entry = guard
            .entry(account_bucket.to_owned())
            .or_insert_with(|| AccountLimitState {
                capacity: cap,
                semaphore: Arc::new(Semaphore::new(cap)),
            });
        if entry.capacity != cap {
            entry.capacity = cap;
            entry.semaphore = Arc::new(Semaphore::new(cap));
        }
        Arc::clone(&entry.semaphore)
    }

    #[allow(clippy::too_many_arguments)] // One request: route, scope, blocks and limits.
    pub async fn translate_blocks(
        self: &Arc<Self>,
        store: Option<Store>,
        route: RouteIdentity,
        scope: FlightScope,
        target_lang: String,
        blocks: Vec<BlockInput>,
        max_concurrency: usize,
        daily_token_budget: i64,
    ) -> TranslateBatchResponse {
        let route_hash = route.route_hash();
        let provider_model = route.provider_model_label();
        let bucket = scope.bucket.clone();
        let keys: Vec<String> = blocks
            .iter()
            .map(|b| route.cache_key(&b.en_markdown, &target_lang))
            .collect();

        let cached_by_key = load_cached_blocks(store.as_ref(), &keys).await;
        let mut final_results: Vec<Option<BlockResult>> = vec![None; blocks.len()];
        let (waiters, to_dispatch, mut degraded) = self.partition_blocks(
            &blocks,
            &keys,
            &cached_by_key,
            &scope,
            daily_token_budget,
            &mut final_results,
        );

        if !to_dispatch.is_empty() {
            let sem = self.semaphore_for(&bucket, max_concurrency);
            match sem.acquire_owned().await {
                Ok(permit) => {
                    let outcomes = self
                        .run_detached_batch(
                            permit,
                            store.clone(),
                            (route, scope.codex.clone()),
                            target_lang,
                            bucket.clone(),
                            to_dispatch,
                        )
                        .await;
                    apply_batch_outcomes(&blocks, outcomes, &mut final_results, &mut degraded);
                }
                Err(_) => {
                    self.clear_inflight(
                        &to_dispatch,
                        &TranslateError::Upstream("limiter closed".into()),
                    );
                }
            }
        }

        await_single_flight_waiters(waiters, &mut final_results, &mut degraded).await;

        let remaining = (daily_token_budget - self.daily_tokens_used(&bucket)).max(0);
        TranslateBatchResponse {
            provider_model,
            route_hash,
            degraded_reason: degraded
                .as_ref()
                .and_then(TranslateError::degraded_code)
                .map(str::to_owned),
            degraded_message: degraded.as_ref().map(TranslateError::message),
            account_label: scope.account_label,
            budget_remaining: remaining,
            results: finalize_results(blocks, final_results),
        }
    }

    fn partition_blocks(
        &self,
        blocks: &[BlockInput],
        keys: &[String],
        cached_by_key: &HashMap<String, String>,
        scope: &FlightScope,
        daily_token_budget: i64,
        final_results: &mut [Option<BlockResult>],
    ) -> (
        Vec<SingleFlightWaiter>,
        Vec<DispatchItem>,
        Option<TranslateError>,
    ) {
        let mut waiters = Vec::new();
        let mut to_dispatch = Vec::new();
        let mut degraded = None;
        let bucket = scope.bucket.as_str();
        let mut inflight = self.inflight.lock();

        for (idx, (block, key)) in blocks.iter().zip(keys.iter()).enumerate() {
            if let Some(md) = cached_by_key.get(key) {
                final_results[idx] = Some(cached_block(block, md));
                continue;
            }
            // An unresolved account fails uncached work; nothing is shared.
            if let Some(refusal) = &scope.refusal {
                final_results[idx] = Some(failed_block(
                    block.id.clone(),
                    block.block_hash.clone(),
                    refusal,
                ));
                degraded = Some(refusal.clone());
                continue;
            }
            // Budget admission precedes the single-flight lookup.
            let used = self.daily_tokens_used(bucket);
            if daily_token_budget <= 0 || used >= daily_token_budget {
                let exceeded = TranslateError::DailyBudgetExceeded;
                final_results[idx] = Some(failed_block(
                    block.id.clone(),
                    block.block_hash.clone(),
                    &exceeded,
                ));
                degraded = Some(exceeded);
                continue;
            }
            let flight = scope.inflight_key(key);
            if let Some(rx) = inflight.get(&flight) {
                waiters.push((idx, block.id.clone(), block.block_hash.clone(), rx.clone()));
                continue;
            }
            let (tx, rx) = watch::channel(None);
            inflight.insert(flight.clone(), rx);
            to_dispatch.push((idx, key.clone(), flight, block.clone(), tx));
        }
        (waiters, to_dispatch, degraded)
    }

    async fn run_detached_batch(
        self: &Arc<Self>,
        permit: tokio::sync::OwnedSemaphorePermit,
        store: Option<Store>,
        (route, codex): (RouteIdentity, Option<Arc<dyn CodexDispatch>>),
        target_lang: String,
        bucket: String,
        to_dispatch: Vec<DispatchItem>,
    ) -> Vec<(usize, InflightOutcome)> {
        let batch_blocks: Vec<BlockInput> = to_dispatch
            .iter()
            .map(|(_, _, _, b, _)| b.clone())
            .collect();
        let dispatch_keys: Vec<(usize, String, BlockInput)> = to_dispatch
            .iter()
            .map(|(idx, key, _, b, _)| (*idx, key.clone(), b.clone()))
            .collect();
        let senders: Vec<(String, watch::Sender<Option<InflightOutcome>>)> = to_dispatch
            .into_iter()
            .map(|(_, _, flight, _, tx)| (flight, tx))
            .collect();

        let coord = Arc::clone(self);
        let handle = tokio::spawn(async move {
            let _permit = permit;
            let upstream_res = coord
                .upstream
                .translate(UpstreamJob {
                    route: route.clone(),
                    target_lang: target_lang.clone(),
                    blocks: batch_blocks,
                    codex,
                })
                .await;
            let (outcomes, verified_entries) = match upstream_res {
                Ok(batch) => {
                    coord.record_tokens(&bucket, batch.tokens_used);
                    if let Some(machine) = &batch.machine_id {
                        coord
                            .last_machine
                            .lock()
                            .insert(bucket.clone(), machine.clone());
                    }
                    evaluate_upstream_batch(&route, &target_lang, dispatch_keys, batch)
                }
                Err(err) => {
                    let errs = dispatch_keys
                        .into_iter()
                        .map(|(idx, _, _)| (idx, Err(err.clone())))
                        .collect();
                    (errs, Vec::new())
                }
            };
            if let Some(ref db) = store
                && !verified_entries.is_empty()
            {
                let _ = db.put_doc_translations(&verified_entries).await;
                // The reader never waits for eviction.
                let writes = coord.cache_writes.fetch_add(1, Ordering::Relaxed);
                if writes.is_multiple_of(TRIM_EVERY_WRITES) {
                    let db = db.clone();
                    let shutdown = coord.shutdown.clone();
                    tokio::spawn(async move {
                        let trim =
                            db.trim_doc_translation_cache_lru(DEFAULT_MAX_BYTES, DEFAULT_MAX_ROWS);
                        let _ = until_shutdown(shutdown, trim).await;
                    });
                }
            }
            let mut inflight = coord.inflight.lock();
            for ((key, tx), (_, outcome)) in senders.into_iter().zip(outcomes.iter()) {
                inflight.remove(&key);
                let _ = tx.send(Some(outcome.clone()));
            }
            outcomes
        });
        handle.await.unwrap_or_default()
    }

    fn clear_inflight(&self, dispatched: &[DispatchItem], err: &TranslateError) {
        let mut inflight = self.inflight.lock();
        for (_, _, flight, _, tx) in dispatched {
            inflight.remove(flight);
            let _ = tx.send(Some(Err(err.clone())));
        }
    }
}

type SingleFlightWaiter = (
    usize,
    String,
    String,
    watch::Receiver<Option<InflightOutcome>>,
);
/// (row, cache key, single-flight key, block, sender).
type DispatchItem = (
    usize,
    String,
    String,
    BlockInput,
    watch::Sender<Option<InflightOutcome>>,
);

fn cached_block(block: &BlockInput, translated_md: &str) -> BlockResult {
    BlockResult {
        id: block.id.clone(),
        block_hash: block.block_hash.clone(),
        status: BlockStatus::Verified,
        translated_md: Some(translated_md.to_owned()),
        unverified_reason: None,
        failure_code: None,
        cached: true,
    }
}

/// The verified cache hits among `blocks`, in request order.
pub async fn cached_results(
    store: Option<&Store>,
    route: &RouteIdentity,
    target_lang: &str,
    blocks: &[BlockInput],
) -> Vec<BlockResult> {
    let keys: Vec<String> = blocks
        .iter()
        .map(|block| route.cache_key(&block.en_markdown, target_lang))
        .collect();
    let hits = load_cached_blocks(store, &keys).await;
    blocks
        .iter()
        .zip(&keys)
        .filter_map(|(block, key)| hits.get(key).map(|md| cached_block(block, md)))
        .collect()
}

fn failed_block(id: String, block_hash: String, err: &TranslateError) -> BlockResult {
    BlockResult {
        id,
        block_hash,
        status: BlockStatus::Failed,
        translated_md: None,
        unverified_reason: Some(err.message()),
        failure_code: Some(err.failure_code().to_owned()),
        cached: false,
    }
}

async fn load_cached_blocks(store: Option<&Store>, keys: &[String]) -> HashMap<String, String> {
    let mut cached_by_key = HashMap::new();
    let Some(db) = store else {
        return cached_by_key;
    };
    if keys.is_empty() {
        return cached_by_key;
    }
    if let Ok(hits) = db.get_doc_translations(keys).await {
        let hit_keys: Vec<String> = hits.iter().map(|h| h.cache_key.clone()).collect();
        for hit in hits {
            cached_by_key.insert(hit.cache_key, hit.translated_md);
        }
        if !hit_keys.is_empty() {
            let db_clone = db.clone();
            tokio::spawn(async move {
                let _ = db_clone
                    .touch_doc_translations_debounced(&hit_keys, now_ms(), DEFAULT_TOUCH_MIN_AGE_MS)
                    .await;
            });
        }
    }
    cached_by_key
}

fn evaluate_upstream_batch(
    route: &RouteIdentity,
    target_lang: &str,
    dispatch_keys: Vec<(usize, String, BlockInput)>,
    batch: UpstreamBatchResult,
) -> (Vec<(usize, InflightOutcome)>, Vec<DocTranslationCacheEntry>) {
    let ts = now_ms();
    let r_hash = route.route_hash();
    let p_label = route.provider_model_label();
    let mut verified_entries = Vec::new();
    let mut outcomes = Vec::with_capacity(dispatch_keys.len());

    for (idx, key, block) in dispatch_keys {
        let outcome = match batch.translations.get(&block.id) {
            Some(translated_md) => match verify_translation(&block.en_markdown, translated_md) {
                ValidationOutcome::Verified => {
                    verified_entries.push(DocTranslationCacheEntry {
                        cache_key: key,
                        route_hash: r_hash.clone(),
                        target_lang: target_lang.to_owned(),
                        provider_model: p_label.clone(),
                        prompt_ver: PROMPT_VER.to_owned(),
                        translated_md: translated_md.clone(),
                        byte_len: i32::try_from(translated_md.len()).unwrap_or(i32::MAX),
                        created_at_ms: ts,
                        last_accessed_ms: ts,
                    });
                    Ok(BlockResult {
                        id: block.id,
                        block_hash: block.block_hash,
                        status: BlockStatus::Verified,
                        translated_md: Some(translated_md.clone()),
                        unverified_reason: None,
                        failure_code: None,
                        cached: false,
                    })
                }
                ValidationOutcome::Unverified(reason) => Ok(BlockResult {
                    id: block.id,
                    block_hash: block.block_hash,
                    status: BlockStatus::Unverified,
                    translated_md: Some(translated_md.clone()),
                    unverified_reason: Some(reason),
                    failure_code: None,
                    cached: false,
                }),
            },
            None => Ok(BlockResult {
                id: block.id,
                block_hash: block.block_hash,
                status: BlockStatus::Failed,
                translated_md: None,
                unverified_reason: Some("provider omitted block from response".to_owned()),
                failure_code: Some("upstream".to_owned()),
                cached: false,
            }),
        };
        outcomes.push((idx, outcome));
    }
    (outcomes, verified_entries)
}

fn apply_batch_outcomes(
    blocks: &[BlockInput],
    outcomes: Vec<(usize, InflightOutcome)>,
    final_results: &mut [Option<BlockResult>],
    degraded: &mut Option<TranslateError>,
) {
    for (idx, outcome) in outcomes {
        match outcome {
            Ok(res) => final_results[idx] = Some(res),
            Err(err) => {
                final_results[idx] = Some(failed_block(
                    blocks[idx].id.clone(),
                    blocks[idx].block_hash.clone(),
                    &err,
                ));
                if err.degraded_code().is_some() {
                    *degraded = Some(err);
                }
            }
        }
    }
}

async fn await_single_flight_waiters(
    waiters: Vec<SingleFlightWaiter>,
    final_results: &mut [Option<BlockResult>],
    degraded: &mut Option<TranslateError>,
) {
    for (idx, id, block_hash, mut rx) in waiters {
        let outcome = loop {
            if let Some(val) = rx.borrow().clone() {
                break val;
            }
            if rx.changed().await.is_err() {
                break Err(TranslateError::Upstream("inflight request dropped".into()));
            }
        };
        match outcome {
            Ok(mut res) => {
                res.id = id;
                res.block_hash = block_hash;
                final_results[idx] = Some(res);
            }
            Err(err) => {
                final_results[idx] = Some(failed_block(id, block_hash, &err));
                if err.degraded_code().is_some() {
                    *degraded = Some(err);
                }
            }
        }
    }
}

fn finalize_results(blocks: Vec<BlockInput>, slots: Vec<Option<BlockResult>>) -> Vec<BlockResult> {
    blocks
        .into_iter()
        .zip(slots)
        .map(|(block, slot)| {
            slot.unwrap_or(BlockResult {
                id: block.id,
                block_hash: block.block_hash,
                status: BlockStatus::Failed,
                translated_md: None,
                unverified_reason: Some("translation did not complete".to_owned()),
                failure_code: Some("upstream".to_owned()),
                cached: false,
            })
        })
        .collect()
}

fn current_utc_day() -> i64 {
    Utc::now().timestamp().div_euclid(86_400)
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_millis()).ok())
        .unwrap_or(0)
}
