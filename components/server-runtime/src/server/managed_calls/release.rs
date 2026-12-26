//! Same-host review records guard against operator mistakes. An agent with
//! a privileged shell can alter this host, including its policies and records.
//! Only the pinned local signer identity may request the review evidence.
//! Each immutable tree needs two fresh calls across different model vendors.
//! No input from the session is a repository, a reviewer or a verdict.
use super::super::agent_tools;
use crate::managed_calls::{
    Purpose, Request,
    history::ContextDocument,
    lifecycle::{Record, State},
    protocol::Action,
};
use crate::provider_family::vendor;
use anyhow::{Context as _, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{fs, path::Path};
mod capture;
mod reader;
mod recovery;
pub use reader::start;
#[cfg(test)]
pub(crate) use reader::test_peer;
#[cfg(test)]
mod tests;

const LABEL: &str = "release_commit";
const PURPOSE: &str = "view_release";
use crate::local_operator::review::{HOST, Policy, ROOT, RUN, policy};
use crate::view_review::{Journal, PROMPT, StartInput, approved};
fn oid(id: &str) -> bool {
    id.len() == 40
        && id
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

fn fixed(commit: &str, operation: &str) -> Result<Request> {
    ensure!(oid(commit), "full commit required");
    Request::parse(&serde_json::to_vec(&json!({
        "schema":1, "request_id":operation, "purpose":"review","instruction":PROMPT,
        "context":{"scope":"current-worktree"},"conversation":{"mode":"fresh"},"access":"read-only",
        "labels":{(LABEL):commit,"review_risk":"high","selection_reason":"Release rules could hide upgrade evidence."}
    }))?).map_err(|cause| anyhow::anyhow!("invalid release review {cause:?}"))
}

fn action(args: &Value, operation: &str) -> Option<Action> {
    let commit = args.get("commit")?.as_str()?;
    if args != &json!({"purpose":PURPOSE,"commit":commit}) {
        return None;
    }
    Some(Action::Start {
        provider: "auto".into(),
        request: Box::new(fixed(commit, operation).ok()?),
        wait_ms: 0,
        preset: None,
    })
}

// Only the dedicated dispatch sets this scope, and only for the exact fixed
// request. The Controller mints the call ID. Its prefix persists with the
// record across restart without changing the retained worker protocol.
tokio::task_local! { static ADMISSION: String; }

pub async fn dispatch(
    state: &std::sync::Arc<crate::server::AppState>,
    meta: &crate::core::SessionMeta,
    ledger: &crate::managed_calls::service::Ledger,
    args: &Value,
    operation: &str,
    origin: &crate::server::background_tasks::CallOrigin,
) -> Option<Value> {
    let call = action(args, operation)?;
    let Action::Start { request, .. } = &call else {
        return None;
    };
    Some(
        ADMISSION
            .scope(
                request.digest(),
                super::dispatch_calls_with_options(state, meta, ledger, call, origin, false),
            )
            .await,
    )
}

pub(super) fn requested(request: &Request) -> bool {
    ADMISSION
        .try_with(|digest| *digest == request.digest())
        .unwrap_or(false)
}

pub(super) fn mint_call_id(request: &Request) -> String {
    cowboy::model::short_id::mint_m(if requested(request) {
        "viewcall"
    } else {
        "call"
    })
}

pub(super) fn recorded(record: &Record) -> bool {
    record.call_id.starts_with("viewcall-")
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Claim {
    purpose: String,
    commit: String,
    tree: String,
    base: String,
    parent: String,
    call: String,
    requester: String,
    provider: String,
    preset: String,
    #[serde(default)]
    model: String,
    digest: String,
    document: String,
    required: Vec<String>,
}

impl Claim {
    fn documents(&self) -> Vec<ContextDocument> {
        vec![ContextDocument {
            name: "release.txt".into(),
            text: self.document.clone(),
        }]
    }

    fn matches(&self, record: &Record) -> bool {
        recorded(record)
            && self.purpose == PURPOSE
            && self.call == record.call_id
            && self.parent == record.placement.parent_session_id
            && self.provider == record.provider
            && record.purpose == Purpose::Review
            && record.preset.as_ref() == Some(&self.preset)
            && record.request_digest == self.digest
            && record.labels.get(LABEL) == Some(&self.commit)
    }

    #[cfg(test)]
    fn reserve(&self, dir: &Path) -> Result<()> {
        self.reserve_in(dir, Journal::open(dir)?)
    }

    fn reserve_in(&self, dir: &Path, journal: Journal<'_>) -> Result<()> {
        self.reserve_with(dir, journal, |_| {})
    }

    fn reserve_with(
        &self,
        dir: &Path,
        mut journal: Journal<'_>,
        step: impl Fn(&str),
    ) -> Result<()> {
        let mut claim = self.clone();
        claim.document = journal.document(&self.document)?;
        claim.required = journal.required()?;
        let slot = journal.start(StartInput {
            commit: &self.commit,
            tree: &self.tree,
            base: &self.base,
            call: &self.call,
            provider: &self.provider,
            preset: &self.preset,
            model: &self.model,
            revision: &claim.revision(),
        })?;
        step("journal");
        let tree = dir.join(format!("tree-{}-{slot}", self.tree));
        let mut out = tempfile::NamedTempFile::new_in(dir)?;
        serde_json::to_writer(&mut out, &claim)?;
        out.as_file().sync_all()?;
        out.persist_noclobber(&tree)
            .map_err(|failure| failure.error)?;
        fs::File::open(dir)?.sync_all()?;
        step("tree");
        fs::hard_link(tree, dir.join(format!("{}-{slot}", self.commit)))?;
        fs::File::open(dir)?.sync_all()?;
        Ok(())
    }

    fn read(dir: &Path, commit: &str, id: &str) -> Result<Self> {
        ensure!(oid(commit), "invalid commit");
        let mut claim: Self = serde_json::from_slice(&fs::read(dir.join(format!("{commit}-1")))?)?;
        if claim.call != id {
            claim = serde_json::from_slice(&fs::read(dir.join(format!("{commit}-2")))?)?;
        }
        ensure!(claim.call == id, "wrong call");
        ensure!(claim.commit == commit, "wrong commit");
        Ok(claim)
    }

    fn load(commit: &str, call: &str) -> Result<Self> {
        let claim = Self::read(Path::new(ROOT), commit, call)?;
        ensure!(
            claim.commit == commit && claim.base == policy()?.approved_base,
            "review policy changed"
        );
        Ok(claim)
    }
}

pub(super) async fn prepare(
    state: &crate::server::AppState,
    generation: Option<&(String, String)>,
    request: &Request,
    parent: &crate::core::SessionMeta,
    provider: &str,
    preset: Option<String>,
    call: &str,
) -> Result<Option<Claim>> {
    if !requested(request) {
        return Ok(None);
    }
    let commit = request
        .labels
        .get(LABEL)
        .context("missing release commit")?;
    ensure!(call.starts_with("viewcall-"), "missing release marker");
    ensure!(
        *request == fixed(commit, &request.request_id)?,
        "invalid release review"
    );
    let preset = preset.context("missing reviewer preset")?;
    ensure!(
        !preset.is_empty() && agent_tools::custom_values(&preset).is_none(),
        "unsigned preset"
    );
    let (version, digest) = generation.context("missing review generation")?;
    let presets = agent_tools::presets_on(state, provider, Some((version, digest)));
    let model = presets
        .as_array()
        .and_then(|list| list.iter().find(|p| p["id"] == preset))
        .and_then(|p| p["values"]["model"].as_str())
        .context("missing signed model")?;
    vendor(provider, model).context("unknown model vendor")?;
    let policy = policy()?;
    let (tree, document) = capture::fetch(&policy, commit).await?;
    Ok(Some(Claim {
        purpose: PURPOSE.into(),
        commit: commit.clone(),
        tree,
        document,
        required: vec![],
        base: policy.approved_base,
        parent: parent.id.clone(),
        call: call.to_owned(),
        requester: parent.provider.clone(),
        provider: provider.into(),
        preset,
        model: model.into(),
        digest: request.digest(),
    }))
}

pub(super) async fn reserve(state: &crate::server::AppState, claim: Option<Claim>) -> Result<()> {
    if let Some(claim) = claim {
        claim.reserve_in(Path::new(ROOT), recovery::current(state).await?)?;
    }
    Ok(())
}

pub(super) fn documents(record: &Record, request: &Request) -> Result<Vec<ContextDocument>> {
    let claim = Claim::load(
        request
            .labels
            .get(LABEL)
            .context("missing release commit")?,
        &record.call_id,
    )?;
    ensure!(
        claim.matches(record) && request.digest() == claim.digest,
        "wrong review input"
    );
    Ok(claim.documents())
}

pub(super) fn independent_presets(
    request: &Request,
    provider: &str,
    runnable: &mut Value,
) -> Result<()> {
    if requested(request) {
        let commit = request
            .labels
            .get(LABEL)
            .context("missing release commit")?;
        policy()?;
        let book = Journal::open(Path::new(ROOT))?;
        filter_vendor(provider, runnable, book.first_vendor(commit))?;
    }
    Ok(())
}

fn filter_vendor(provider: &str, runnable: &mut Value, first: Option<&str>) -> Result<()> {
    let presets = runnable.as_array_mut().context("no review presets")?;
    presets.retain(|p| {
        p["values"]["model"]
            .as_str()
            .and_then(|m| vendor(provider, m))
            .is_some_and(|v| Some(v) != first)
    });
    ensure!(!presets.is_empty(), "no independent review vendor");
    Ok(())
}

pub(super) fn admission_lost(request: &Request, call: &str) {
    if requested(request)
        && let Err(cause) = Journal::open(Path::new(ROOT)).and_then(|mut j| j.lost(call))
    {
        tracing::warn!(%cause,%call,"cannot settle unadmitted review");
    }
}

pub(super) fn before_terminal(record: &Record, text: &str) -> Result<bool> {
    let commit = record.labels.get(LABEL).context("missing commit")?;
    let usable = Claim::load(commit, &record.call_id)
        .and_then(|claim| claim.evidence(record))
        .is_ok();
    let account = record
        .provider_account_id
        .as_ref()
        .map_or("", |id| id.as_str());
    Journal::open(Path::new(ROOT))?.before_terminal(&record.call_id, account, text, usable)
}

pub(super) fn commit_approval(record: &Record, text: &str) -> Result<()> {
    let account = record
        .provider_account_id
        .as_ref()
        .context("missing reviewer")?;
    Journal::open(Path::new(ROOT))?.finish(&record.call_id, account.as_str(), text, true)
}

impl Claim {
    fn revision(&self) -> String {
        use sha2::{Digest as _, Sha256};
        crate::managed_calls::canonical_digest(&json!({
            "profile":"read_only_v1",
            "documents":[{"name":"release.txt","sha256":format!("{:x}",Sha256::digest(self.document.as_bytes()))}]
        }))
    }

    fn binding(&self, record: &Record) -> Result<Value> {
        ensure!(
            self.matches(record)
                && record.input_revision.as_ref() == Some(&self.revision())
                && record.provider_account_id.is_some()
                && record.provider_generation_digest.is_some()
                && record.configuration.as_ref().and_then(|c| c.get("model")) == Some(&self.model)
                && super::runner::reviewed_by_reviewer(record),
            "unverified review"
        );
        let vendor = vendor(&self.provider, &self.model).context("unknown reviewer vendor")?;
        Ok(
            json!({"model":self.model,"vendor":vendor,"purpose":self.purpose,"commit":self.commit,"tree":self.tree,"base":self.base,
            "call":self.call,"requester":self.requester,"provider":self.provider,
            "account":record.provider_account_id,"preset":self.preset}),
        )
    }

    fn evidence(&self, record: &Record) -> Result<Value> {
        let mut binding = self.binding(record)?;
        let result = record.result.as_ref().context("no review")?;
        ensure!(
            record.state == State::Completed
                && record.error.is_none()
                && record.cancel_requested_at_ms.is_none()
                && result["truncated"] == false
                && result["release"] == binding
                && result.get("reused_from").is_none(),
            "no fresh verdict"
        );
        approved(
            result["text"].as_str().context("missing verdict")?,
            &self.required,
        )?;
        binding["verdict"] = json!("approve");
        binding["open_high_or_critical"] = json!(0);
        Ok(binding)
    }
}

#[cfg(test)]
thread_local! {
    static EVENTS: std::cell::RefCell<Vec<Value>> = const { std::cell::RefCell::new(Vec::new()) };
}

fn log(event: Value) {
    tracing::warn!(%event, "release review refused");
    #[cfg(test)]
    EVENTS.with(|events| events.borrow_mut().push(event));
}

fn refusal(
    reason: &'static str,
    commit: Option<&String>,
    session: &str,
    call: &str,
    cause: &anyhow::Error,
) -> &'static str {
    log(
        json!({"reason":reason,"commit":commit.filter(|id|oid(id)),"session":session,"call":call,"cause":format!("{cause:#}")}),
    );
    reason
}

pub(super) fn admission(
    request: &Request,
    session: &str,
    call: &str,
    cause: &anyhow::Error,
) -> &'static str {
    refusal(
        "release_review_unavailable",
        request.labels.get(LABEL),
        session,
        call,
        cause,
    )
}

pub(super) fn reservation(
    request: &Request,
    session: &str,
    call: &str,
    cause: &anyhow::Error,
) -> &'static str {
    let reason = if cause
        .downcast_ref::<std::io::Error>()
        .is_some_and(|e| e.kind() == std::io::ErrorKind::AlreadyExists)
    {
        "release_review_already_reserved"
    } else {
        "release_review_storage_error"
    };
    refusal(reason, request.labels.get(LABEL), session, call, cause)
}

pub(super) fn bind(
    record: &Record,
    result: &mut Value,
) -> Option<crate::managed_calls::lifecycle::CallError> {
    let commit = record.labels.get(LABEL);
    match commit
        .context("missing release commit")
        .and_then(|id| Claim::load(id, &record.call_id))
        .and_then(|c| {
            let binding = c.binding(record)?;
            if result["structured"]["verdict"] == "approve"
                && approved(result["text"].as_str().unwrap_or_default(), &c.required).is_err()
            {
                return Err(anyhow::anyhow!(
                    "approval leaves unresolved or missing findings"
                ));
            }
            Ok(binding)
        }) {
        Ok(binding) => {
            result["release"] = binding;
            None
        }
        Err(cause) => {
            let reason = refusal(
                "release_review_binding_failed",
                commit,
                &record.placement.parent_session_id,
                &record.call_id,
                &cause,
            );
            let message = "Unable to verify the release review binding. This result cannot authorize signing.";
            result["release_error"] = json!(reason);
            result["structured"] = Value::Null;
            // Keep the original review text for recovery. The call error carries the explanation.
            Some(crate::managed_calls::lifecycle::CallError::new(
                reason,
                Some(message.into()),
            ))
        }
    }
}

pub(crate) fn main_tip() -> Result<String> {
    let p = crate::local_operator::review::host_policy()?;
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(capture::main_tip(&p.remote))
}
