//! On startup, recover the peer watch's remaining time or submit a catch-up
//! based on the prompt evidence the Hub restored.
use super::*;
use crate::core::WorkOwner;
use crate::server::startup_tasks::{
    RUNTIME_RECONCILIATION_MACHINE_ABSENCE_LIMIT, runtime_machine_settled,
};
use crate::store::PeerNoticeKind;
use crate::store::agent_api_operations::peer_watches::{
    PeerWatchAdmission, PeerWatchAdmissionMode,
};

const STARTUP_DELAY: Duration = Duration::from_secs(10);
const NOTICE_ACK_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_RETRY_DELAY: Duration = Duration::from_secs(30);

#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(super) enum Terminal {
    Discard,
    Notice {
        key: String,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        outcome: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
        /// Exact failed-launch revision when this initial watch observed it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        startup_failure_seq: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        batch_cmid: Option<String>,
        /// Membership is recorded before enqueueing so a crash partway
        /// through tagging cannot split a batch into individual notices.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        batch_members: Vec<wave::Member>,
    },
}

impl Terminal {
    pub(super) fn notice(key: String, text: String) -> Self {
        Self::Notice {
            key,
            text,
            outcome: None,
            detail: None,
            startup_failure_seq: None,
            batch_cmid: None,
            batch_members: Vec::new(),
        }
    }

    pub(super) fn refused(key: String, text: String, detail: &str) -> Self {
        Self::Notice {
            key,
            text,
            outcome: Some("refused".into()),
            detail: Some(detail.to_owned()),
            startup_failure_seq: None,
            batch_cmid: None,
            batch_members: Vec::new(),
        }
    }

    pub(super) fn with_startup_failure(mut self, seq: Option<u64>) -> Self {
        if let Self::Notice {
            startup_failure_seq,
            ..
        } = &mut self
        {
            *startup_failure_seq = seq;
        }
        self
    }

    pub(super) fn startup_failure_seq(&self) -> Option<u64> {
        match self {
            Self::Notice {
                startup_failure_seq,
                ..
            } => *startup_failure_seq,
            Self::Discard => None,
        }
    }

    #[cfg(test)]
    pub(super) fn set_batch(&mut self, cmid: &str, members: &[wave::Member]) {
        if let Self::Notice {
            batch_cmid,
            batch_members,
            ..
        } = self
        {
            *batch_cmid = Some(cmid.to_owned());
            *batch_members = members.to_vec();
        }
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
pub(super) struct SavedReminder {
    pub cmid: String,
    pub kind: Reminder,
    pub ids: Vec<String>,
}

impl SavedReminder {
    pub(super) fn new(key: &str, kind: Reminder, ids: Vec<String>) -> Self {
        Self {
            cmid: format!("{}{key}", crate::agent_model::PEER_NOTICE_PREFIX),
            kind,
            ids,
        }
    }

    pub(super) fn index(&self) -> Option<usize> {
        self.cmid
            .rsplit_once(':')?
            .1
            .strip_prefix('r')?
            .parse()
            .ok()
    }
}

pub(super) async fn save_reminders(
    state: &AppState,
    record: &PeerWatch,
    reminders: &[SavedReminder],
) -> bool {
    let Some(store) = &state.store else {
        return true;
    };
    let encoded = serde_json::to_string(reminders).expect("reminder metadata serializes");
    // Only the advisory to the owner comes here once the ledger has the watch.
    if in_ledger::moved(state).await == Some(true) {
        return in_ledger::remind(store, record, None).await.is_ok();
    }
    match store.save_peer_watch_reminders(record, &encoded).await {
        Ok(()) => true,
        Err(error) => {
            tracing::warn!(sender = %record.sender, %error, "peer reminder was not saved");
            false
        }
    }
}

async fn retry<T, F>(mut operation: impl FnMut() -> F) -> anyhow::Result<T>
where
    F: Future<Output = anyhow::Result<T>>,
{
    for delay in [100, 400, 1_600] {
        if let Ok(result) = operation().await {
            return Ok(result);
        }
        tokio::time::sleep(Duration::from_millis(delay)).await;
    }
    operation().await
}

/// Admit the new watch under the `[sender, target]` session locks. `None`
/// means the Store stayed unavailable and the watch runs without confirmed
/// restart recovery; a refusal means the watch must not start at all.
pub(super) async fn persist(
    state: &AppState,
    store: &Store,
    record: &PeerWatch,
) -> Option<PeerWatchAdmission> {
    let live = PeerWatchAdmissionMode::Live;
    let admitted = if leased::is_all_of_the_hub(state, record) {
        retry(|| store.admit_peer_watch(record, live)).await
    } else {
        // A lease that failed half-way ends, and is not granted again.
        leased::admit(state, store, record, live).await
    };
    match admitted {
        Ok(admission) => Some(admission),
        Err(error) => {
            tracing::warn!(sender = %record.sender, target = %record.target, %error, "peer watch will run without confirmed restart recovery");
            None
        }
    }
}

pub(super) async fn backoff(
    shutdown: &tokio::sync::watch::Receiver<bool>,
    delay: &mut Duration,
) -> bool {
    let mut shutdown = shutdown.clone();
    if *shutdown.borrow() {
        return false;
    }
    tokio::select! {
        () = tokio::time::sleep(*delay) => {
            *delay = (*delay * 2).min(MAX_RETRY_DELAY);
            true
        }
        _ = shutdown.wait_for(|stopping| *stopping) => false,
    }
}

/// A missing target still gets the ordinary gone-session treatment. A live
/// replacement must never inherit the previous session's notice.
pub(super) async fn same_recovered_sessions(
    store: &Store,
    hub: &Hub,
    record: &PeerWatch,
) -> anyhow::Result<bool> {
    if record.generation == GENERATION.as_str() {
        return Ok(true);
    }
    let births = store.peer_watch_session_births(record).await?;
    Ok(matches_session_births(
        record,
        births,
        hub.session_info(&record.target).is_some(),
    ))
}

fn matches_session_births(
    record: &PeerWatch,
    (sender, target): (Option<i64>, Option<i64>),
    target_live: bool,
) -> bool {
    sender.is_some()
        && sender == record.sender_created_at_ms
        && if target.is_some() {
            target == record.target_created_at_ms
        } else {
            !target_live
        }
}

pub(super) fn initial_startup_failure_revision(hub: &Hub, record: &PeerWatch) -> Option<u64> {
    if record.kind != "create"
        || !crate::runtime_wire::delegation_goal::is_creation_prompt(
            &record.target,
            Some(&record.prompt),
        )
    {
        return None;
    }
    hub.startup_failure_revision(&record.target, &record.sender, record.owner.as_deref())
}

/// The outcome stays in the row while the session that waits for it is held or moves.
fn somebody_has(hub: &Hub, sender: &str) -> anyhow::Result<()> {
    let nobody = hub.work_owner(sender) == WorkOwner::Nobody;
    anyhow::ensure!(!nobody, "nobody has the peer notice sender now");
    Ok(())
}

pub(super) async fn enqueue_confirmed(
    state: &AppState,
    store: &Store,
    record: &PeerWatch,
    key: &str,
    text: &str,
    startup_failure_seq: Option<u64>,
) -> anyhow::Result<()> {
    somebody_has(&state.hub, &record.sender)?;
    let watches = vec![durable::watch_key(record)];
    if deliverable_title(&state.hub, record).is_none()
        || !same_recovered_sessions(store, &state.hub, record).await?
    {
        return durable::retire_watches(store, &watches).await;
    }
    let cmid = format!("{}{key}", crate::agent_model::PEER_NOTICE_PREFIX);
    arm_startup_cleanup(&state.hub, record, startup_failure_seq, Some(&cmid));
    let spec = durable::Spec {
        sender: &record.sender,
        owner: record.owner.as_deref(),
        cmid: &cmid,
        kind: durable::watch_notice_kind(&cmid),
        member_keys: vec![durable::member_key(record)],
        startup_failure_json: durable::startup_failure_json(startup_failure_seq),
        text,
        watches,
    };
    durable::commit(state, store, record, spec).await
}

/// Validate every member, not just the first notice in the batch, against
/// the sender/target owners and (for recovered watches) session incarnations,
/// then commit the whole wave atomically: one `wave` ledger row, the
/// recipient's queue copy and the retirement of every member watch.
pub(super) async fn enqueue_confirmed_batch(
    state: &AppState,
    store: &Store,
    notices: &[wave::Notice],
    cmid: &str,
) -> anyhow::Result<()> {
    let sender = &notices[0].record.sender;
    somebody_has(&state.hub, sender)?;
    let watches: Vec<_> = notices
        .iter()
        .map(|notice| durable::watch_key(&notice.record))
        .collect();
    let mut valid = Vec::new();
    for notice in notices {
        if !leased::is_given_up(state, &notice.record)
            && same_recovered_sessions(store, &state.hub, &notice.record).await?
        {
            valid.push(notice);
        }
    }
    valid.retain(|notice| deliverable_title(&state.hub, &notice.record).is_some());
    let Some(first) = valid.first() else {
        return durable::retire_watches(store, &watches).await;
    };
    for notice in &valid {
        arm_startup_cleanup(
            &state.hub,
            &notice.record,
            notice.terminal.startup_failure_seq(),
            Some(cmid),
        );
    }
    let text = wave::combined_text(&valid);
    let spec = durable::Spec {
        sender,
        owner: first.record.owner.as_deref(),
        cmid,
        kind: PeerNoticeKind::Wave,
        member_keys: valid
            .iter()
            .map(|notice| durable::member_key(&notice.record))
            .collect(),
        startup_failure_json: None,
        text: &text,
        watches,
    };
    durable::commit(state, store, &first.record, spec).await
}

/// Record the cleanup intent ahead of the actual notice queue write. This
/// must not gate delivery: if the child changed or cleanup is unsafe, the
/// parent is still entitled to the watch outcome.
pub(super) fn arm_startup_cleanup(
    hub: &Hub,
    record: &PeerWatch,
    seq: Option<u64>,
    cmid: Option<&str>,
) {
    if let Some(seq) = seq {
        hub.note_startup_failure_cleanup(
            &record.target,
            &record.sender,
            record.owner.as_deref(),
            seq,
            cmid,
        );
    }
}

/// The same scoped, acknowledged pending-queue writer owns any internal
/// Session notice, including built-in Service diagnostic notices. No new
/// Session mutation edge is introduced by a producer.
pub(in crate::server) struct ConfirmedNoticeCommit {
    sender: String,
    _commit: tokio::sync::OwnedMutexGuard<()>,
}

pub(in crate::server) async fn begin_confirmed_notice(
    hub: &Hub,
    sender: &str,
) -> ConfirmedNoticeCommit {
    ConfirmedNoticeCommit {
        sender: sender.to_owned(),
        _commit: hub.pending_commit_lock(sender).await,
    }
}

pub(in crate::server) async fn write_confirmed_notice_queue(
    hub: &Hub,
    commit: &ConfirmedNoticeCommit,
    owner: Option<&str>,
    cmid: &str,
    text: &str,
) -> anyhow::Result<String> {
    let write = hub
        .queue_durable_peer_notice(&commit.sender, owner, cmid, text)
        .ok_or_else(|| anyhow::anyhow!("peer notice queue write not yet admitted"))?;
    match tokio::time::timeout(NOTICE_ACK_TIMEOUT, write.ack).await {
        Ok(Ok(Ok(true))) => Ok(write.row_id),
        _ => anyhow::bail!("peer notice queue row was not acknowledged"),
    }
}

pub(in crate::server) async fn write_confirmed_notice(
    hub: &Hub,
    commit: &ConfirmedNoticeCommit,
    owner: Option<&str>,
    cmid: &str,
    text: &str,
) -> anyhow::Result<String> {
    // Route live `signal-digest:` emissions through the durable `peer_notices`
    // ledger at emit time (including foreign-collision rebinding) so they are
    // protected by `session_work` and recovery before any checkpoint advances.
    if cmid
        .strip_prefix(crate::agent_model::PEER_NOTICE_PREFIX)
        .is_some_and(|rest| rest.starts_with("signal-digest:"))
        && let Some(store) = hub.residency_store()
    {
        let spec = super::durable::Spec {
            sender: &commit.sender,
            owner,
            cmid,
            kind: PeerNoticeKind::SignalDigest,
            member_keys: Vec::new(),
            startup_failure_json: None,
            text,
            watches: Vec::new(),
        };
        return match super::durable::stage(hub, &store, commit, &spec).await? {
            super::durable::Staged::Queued { row_id } => Ok(row_id),
            // An actor is told with the next round.
            super::durable::Staged::Settled | super::durable::Staged::Told => Ok(String::new()),
        };
    }
    write_confirmed_notice_queue(hub, commit, owner, cmid, text).await
}

pub(in crate::server) fn wake_confirmed_notice(hub: &Hub, sender: &str, row: &str) {
    if !row.is_empty() {
        hub.drain_peer_notice(sender, row);
    }
}

pub(super) async fn save_terminal(
    store: &Store,
    record: &PeerWatch,
    terminal: &Terminal,
) -> anyhow::Result<()> {
    let encoded = serde_json::to_string(terminal).expect("terminal notice serializes");
    store.save_peer_watch_terminal(record, &encoded).await
}

/// Hold the open registration until the individual outcome is durable; a
/// crash while the completion is being held can then recover that outcome.
/// A watch whose initial best-effort INSERT failed must not wait in a wave
/// without a restart record. Restore that record when the endpoints still
/// exist, or return an immediate (best-effort) settlement for a gone peer.
/// `None` means shutdown; `Some(true)` permits holding (in-memory mode
/// has no restart guarantee), while `Some(false)` requires immediate delivery.
pub(super) async fn capture_live(
    state: &AppState,
    record: &PeerWatch,
    terminal: &Terminal,
) -> Option<bool> {
    let Some(store) = &state.store else {
        return Some(true);
    };
    let mut delay = POLL;
    while !*state.shutdown.borrow() {
        let capture = async {
            let exists = store
                .peer_watch_exists(
                    &record.sender,
                    &record.target,
                    &record.prompt,
                    &record.generation,
                )
                .await?;
            if !exists {
                if record.generation != GENERATION.as_str()
                    || !matches!(terminal, Terminal::Notice { .. })
                    || state.hub.status(&record.target).is_none()
                    || deliverable_title(&state.hub, record).is_none()
                {
                    return Ok::<_, anyhow::Error>(false);
                }
                // Re-admission of an existing obligation: the sender must still
                // be live, the target only has to exist.
                if leased::admit(state, store, record, PeerWatchAdmissionMode::Recovery).await?
                    != PeerWatchAdmission::Admitted
                {
                    return Ok::<_, anyhow::Error>(false);
                }
            }
            save_terminal(store, record, terminal).await?;
            Ok(true)
        };
        match capture.await {
            Ok(durable) => return Some(durable),
            Err(error) => {
                tracing::warn!(sender = %record.sender, target = %record.target, %error, "peer terminal capture will retry");
            }
        }
        if !backoff(&state.shutdown, &mut delay).await {
            return None;
        }
    }
    None
}

pub(super) struct RecoveryJob {
    record: PeerWatch,
    confirmed: bool,
}

impl RecoveryJob {
    pub(super) fn new(record: PeerWatch) -> Self {
        Self {
            record,
            confirmed: false,
        }
    }

    fn prepare_terminal(&mut self, terminal: &Terminal) {
        self.record.terminal =
            Some(serde_json::to_string(terminal).expect("terminal notice serializes"));
    }

    #[cfg(test)]
    pub(super) async fn settle_for_test(
        &mut self,
        state: &AppState,
        store: &Store,
    ) -> anyhow::Result<()> {
        self.settle(state, store).await
    }

    async fn settle(&mut self, state: &AppState, store: &Store) -> anyhow::Result<()> {
        if !self.confirmed {
            let encoded = self
                .record
                .terminal
                .as_deref()
                .expect("terminal outcome captured");
            let terminal = serde_json::from_str::<Terminal>(encoded)?;
            if store.watches_have_moved().await? {
                in_ledger::settle(state, store, &self.record, &terminal, false).await?;
                self.confirmed = true;
                return Ok(());
            }
            store
                .save_peer_watch_terminal(&self.record, encoded)
                .await?;
            if let Terminal::Notice {
                key,
                text,
                batch_cmid,
                startup_failure_seq,
                ..
            } = terminal
            {
                let key = batch_cmid
                    .as_deref()
                    .and_then(|cmid| cmid.strip_prefix(crate::agent_model::PEER_NOTICE_PREFIX))
                    .unwrap_or(&key);
                // The commit retires this watch atomically with the notice.
                enqueue_confirmed(state, store, &self.record, key, &text, startup_failure_seq)
                    .await?;
                self.confirmed = true;
                return Ok(());
            }
            self.confirmed = true;
        }
        store.delete_peer_watch(&self.record).await
    }
}

pub(super) async fn finish_live(
    state: &AppState,
    registration: &registry::Registration,
    record: &PeerWatch,
    settled: Settlement,
) {
    let Settlement {
        terminal,
        deferrable,
    } = settled;
    if leased::is_given_up(state, record) {
        return registration.hide();
    }
    match in_ledger::moved(state).await {
        Some(false) => {}
        Some(true) => {
            return in_ledger::finish(state, registration, record, &terminal, deferrable).await;
        }
        None => return,
    }
    let Some(can_hold) = capture_live(state, record, &terminal).await else {
        return;
    };
    if matches!(terminal, Terminal::Notice { .. }) {
        let notice = wave::Notice {
            record: record.clone(),
            terminal,
        };
        registration
            .settle(notice, deferrable && can_hold)
            .deliver(state)
            .await;
        return;
    }
    registration.hide();
    // An inline reply is armed only after the recipient's successful turn
    // was confirmed; unlike a queued notice, it has no transcript cmid.
    session_trash::reap_startup_failures(state, Some(&record.sender)).await;
    let Some(store) = &state.store else {
        return;
    };
    let mut delay = POLL;
    while !*state.shutdown.borrow() {
        match store.delete_peer_watch(record).await {
            Ok(()) => return leased::changed(state, &[&record.sender, &record.target]).await,
            Err(error) => {
                tracing::warn!(sender = %record.sender, target = %record.target, %error, "peer watch settlement will retry")
            }
        }
        if !backoff(&state.shutdown, &mut delay).await {
            return;
        }
    }
}

/// The durable watches already occupy slots during the restart grace and
/// runtime reconciliation. Only open, same-incarnation Codex executors of
/// their original parent are held; terminal notification retries are not.
pub(in crate::server) async fn recoverable_codex_watches(
    state: &AppState,
) -> anyhow::Result<Vec<PeerWatch>> {
    let Some(store) = &state.store else {
        return Ok(Vec::new());
    };
    let rows = store.peer_watches_before_generation(&GENERATION).await?;
    let mut open = Vec::new();
    for record in rows {
        if record.terminal.is_none()
            && gate::delegated_codex(
                &state.hub,
                &record.sender,
                record.owner.as_deref(),
                &record.target,
            )
            && deliverable_title(&state.hub, &record).is_some()
            && same_recovered_sessions(store, &state.hub, &record).await?
        {
            open.push(record);
        }
    }
    Ok(open)
}

pub async fn recover(state: Arc<AppState>) {
    tokio::join!(recover_watches(&state), leased::run(&state));
}

async fn recover_watches(state: &Arc<AppState>) {
    let Some(store) = state.store.as_ref() else {
        return;
    };
    let started = DeadlineClock::now();
    tokio::time::sleep(STARTUP_DELAY).await;
    let mut delay = POLL;
    let rows = loop {
        if *state.shutdown.borrow() {
            return;
        }
        let scan = async {
            gate::ensure_recovered(state).await?;
            store.resume_moved_watches().await?;
            store.peer_watches_before_generation(&GENERATION).await
        };
        match scan.await {
            Ok(rows) => break rows,
            Err(error) => tracing::warn!(%error, "peer watch recovery scan will retry"),
        }
        if !backoff(&state.shutdown, &mut delay).await {
            return;
        }
    };
    let (mut batches, rows) = wave::recover_batches(rows);
    let mut pending: Vec<_> = rows.into_iter().map(RecoveryJob::new).collect();
    delay = POLL;
    while (!pending.is_empty() || !batches.is_empty()) && !*state.shutdown.borrow() {
        let mut retry_batches = Vec::new();
        for mut batch in batches {
            if *state.shutdown.borrow() {
                return;
            }
            if let Err(error) = batch.settle(state).await {
                tracing::warn!(%error, "recovered peer wave settlement will retry");
                retry_batches.push(batch);
            }
        }
        batches = retry_batches;
        let mut deferred = Vec::new();
        for job in pending {
            if *state.shutdown.borrow() {
                return;
            }
            if let Some(job) = recover_one(state, store, job, started.elapsed()).await {
                deferred.push(job);
            }
        }
        pending = deferred;
        if (!pending.is_empty() || !batches.is_empty())
            && !backoff(&state.shutdown, &mut delay).await
        {
            return;
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum RestartAction {
    Watch { remaining: Duration, ran: bool },
    Finished(Outcome),
    Unknown(&'static str),
}

fn restart_action(progress: PromptProgress, elapsed: Duration) -> RestartAction {
    let remaining = MAX_WATCH.saturating_sub(elapsed);
    if remaining.is_zero() {
        return RestartAction::Unknown(progress.code());
    }
    match progress {
        PromptProgress::Queued | PromptProgress::Running => RestartAction::Watch {
            remaining,
            ran: progress == PromptProgress::Running,
        },
        PromptProgress::Finished {
            stop_reason,
            echo_seq,
        } => RestartAction::Finished(Outcome::Finished {
            stop_reason,
            echo_seq,
        }),
        PromptProgress::Stopped(status) => RestartAction::Finished(Outcome::Stopped(status)),
        PromptProgress::Drafted => RestartAction::Finished(Outcome::Drafted),
        PromptProgress::Gone => RestartAction::Finished(Outcome::Gone),
        PromptProgress::Unknown => RestartAction::Unknown(progress.code()),
    }
}

/// Resolve each recovered watch once or defer it. Re-armed rows are owned
/// exclusively by their new watch task after leaving this recovery pass.
pub(super) async fn recover_one(
    state: &Arc<AppState>,
    store: &Store,
    mut job: RecoveryJob,
    reconcile_age: Duration,
) -> Option<RecoveryJob> {
    // A target that is held or on its way is not gone.
    if job.record.terminal.is_none() && leased::waits(&state.hub, &job.record) {
        return Some(job);
    }
    match same_recovered_sessions(store, &state.hub, &job.record).await {
        Ok(true) => {}
        Ok(false) => {
            gate::release_recovered(state, &job.record);
            match in_ledger::retire(store, &job.record).await {
                Ok(()) => return None,
                Err(error) => {
                    tracing::warn!(sender = %job.record.sender, %error, "recycled peer watch retirement will retry");
                    return Some(job);
                }
            }
        }
        Err(error) => {
            tracing::warn!(sender = %job.record.sender, %error, "peer watch identity check will retry");
            return Some(job);
        }
    }
    if job.record.terminal.is_none() {
        let terminal = match recover_active(state, &job.record, reconcile_age).await {
            ActiveRecovery::Deferred => return Some(job),
            ActiveRecovery::Rearmed => return None,
            ActiveRecovery::Terminal(terminal) => terminal,
        };
        job.prepare_terminal(&terminal);
    }
    gate::release_recovered(state, &job.record);
    match job.settle(state, store).await {
        Ok(()) => None,
        Err(error) => {
            tracing::warn!(sender = %job.record.sender, target = %job.record.target, %error, "recovered peer watch settlement will retry");
            Some(job)
        }
    }
}

enum ActiveRecovery {
    Deferred,
    Rearmed,
    Terminal(Terminal),
}

async fn recover_active(
    state: &Arc<AppState>,
    record: &PeerWatch,
    reconcile_age: Duration,
) -> ActiveRecovery {
    let Some(title) = deliverable_title(&state.hub, record) else {
        return ActiveRecovery::Terminal(Terminal::Discard);
    };
    let checked_at = DeadlineClock::now();
    let elapsed = chrono::Utc::now()
        .timestamp_millis()
        .saturating_sub(record.started_at_ms);
    let elapsed = Duration::from_millis(u64::try_from(elapsed).unwrap_or_default());
    // A snapshot can settle the Hub's Busy marker before the Machine has
    // completed its replay. Give that connection its usual settlement window.
    let reconciling = state
        .hub
        .session_runtime_reconciliation_pending(&record.target)
        || state.hub.session_info(&record.target).is_some_and(|info| {
            !runtime_machine_settled(
                &state.machine_control,
                &state.runtime_router,
                &info.meta.machine_id,
                reconcile_age >= RUNTIME_RECONCILIATION_MACHINE_ABSENCE_LIMIT,
            )
        });
    let mut goal = pending::GoalWatch::new(state, record);
    let resolved = match goal.resolve(state, record).await {
        Ok(resolved) => resolved,
        Err(error) => {
            tracing::warn!(target = %record.target, prompt = %record.prompt, %error,
                "peer watch recovery prompt evidence unavailable; recovery will retry");
            return ActiveRecovery::Deferred;
        }
    };
    if waits_for_runtime(&resolved.progress, elapsed, reconciling) {
        return ActiveRecovery::Deferred;
    }
    let watch = Watch {
        record: record.clone(),
        grace: None,
    };
    let action = if initial_startup_failure_revision(&state.hub, record).is_some()
        && (matches!(resolved.progress, PromptProgress::Unknown)
            || state.hub.session_is_trashed(&record.target)
            || elapsed >= MAX_WATCH)
    {
        RestartAction::Finished(Outcome::Stopped(Status::Crashed))
    } else {
        restart_action(resolved.progress, elapsed)
    };
    match action {
        RestartAction::Watch { remaining, ran } => {
            let Ok(Some(slot)) = reserve() else {
                return ActiveRecovery::Deferred;
            };
            let registration = gate::register_recovered(state, record, || {
                registry::Registration::new(Arc::clone(state), slot, &watch)
            });
            spawn_watch(
                state,
                registration,
                watch,
                checked_at + remaining,
                ran,
                None,
            );
            ActiveRecovery::Rearmed
        }
        RestartAction::Finished(outcome) => {
            match completion(state, &watch, &outcome, resolved.summary.as_ref()).await {
                Ok((terminal, _)) => ActiveRecovery::Terminal(terminal),
                Err(error) => {
                    tracing::warn!(%error, "recovered executor outcome will retry");
                    ActiveRecovery::Deferred
                }
            }
        }
        RestartAction::Unknown(progress) => ActiveRecovery::Terminal(Terminal::notice(
            format!("{}:{}:restart", record.target, record.prompt),
            catch_up_text(record, &title, progress),
        )),
    }
}

fn waits_for_runtime(progress: &PromptProgress, elapsed: Duration, reconciling: bool) -> bool {
    reconciling && elapsed < MAX_WATCH && !matches!(progress, PromptProgress::Finished { .. })
}

fn catch_up_text(record: &PeerWatch, title: &str, state: &str) -> String {
    let PeerWatch { target, prompt, .. } = record;
    format!(
        "[Matrix] Controller restarted while watching your message {prompt} to session {target}{title}; \
         current state: {state}. Inspect it with matrix_read: \
         matrix.sessions.history(\"{target}\",{{limit:6,chars:2000}}) before deciding whether to follow up."
    )
}

#[cfg(test)]
mod tests {
    use super::super::tests as fixtures;
    use super::*;
    use crate::server::capability_exposure::test_support::OWNER_ID;

    fn old_record(target: &str) -> PeerWatch {
        let mut record = Watch::new(
            "planner".into(),
            Some(OWNER_ID.into()),
            target.into(),
            "brief".into(),
            false,
        )
        .record;
        record.generation = "previous-controller".into();
        record
    }

    #[tokio::test]
    async fn peer_watch_rearms_a_restored_running_or_queued_prompt() {
        let fixture = fixtures::fixture().await;
        fixture.add("planner", "codex", false).await;
        fixtures::store_long_turn(&fixture, "executor", false).await;
        let state = &fixture.state;
        let record = old_record("executor");
        let store = state.store.as_ref().unwrap();
        store.insert_peer_watch(&record).await.unwrap();
        let record = store
            .peer_watches_before_generation(&GENERATION)
            .await
            .unwrap()
            .pop()
            .unwrap();
        assert!(matches!(
            recover_active(state, &record, RUNTIME_RECONCILIATION_MACHINE_ABSENCE_LIMIT).await,
            ActiveRecovery::Rearmed
        ));
        assert!(state.peer_watches.has_open_watch_for_target("executor"));

        fixture.add("queued", "codex", false).await;
        state.hub.set_status("queued", Status::Busy, None);
        state.hub.submit(
            "queued",
            "brief".into(),
            Vec::new(),
            Some("brief".into()),
            &crate::prompt_origin::RequestCaller::Person,
        );
        assert!(matches!(
            recover_active(
                state,
                &old_record("queued"),
                RUNTIME_RECONCILIATION_MACHINE_ABSENCE_LIMIT
            )
            .await,
            ActiveRecovery::Rearmed
        ));
        assert!(state.peer_watches.has_open_watch_for_target("queued"));
    }

    #[tokio::test]
    async fn peer_watch_goal_recovery_uses_retained_durable_goal_and_native_turn_evidence() {
        use crate::runtime_wire::delegation_goal::GOAL_EVIDENCE_UPDATE;
        let fixture = fixtures::fixture().await;
        fixture.add("planner", "codex", false).await;
        let state = &fixture.state;
        let store = state.store.as_ref().unwrap();
        for (target, terminal) in [("goal-running", false), ("goal-done", true)] {
            fixture.add(target, "codex", false).await;
            state.hub.set_setting(
                format!(
                    "{}{target}",
                    crate::core::settings_keys::DELEGATION_TASK_PREFIX
                ),
                json!({"planner":"planner","task_id":"build","goal_mode":true}),
            );
            let goal = |status| json!({"sessionUpdate":GOAL_EVIDENCE_UPDATE,"_meta":{"cowboyGoal":{"status":status}}});
            let boundary = |phase| json!({"sessionUpdate":GOAL_EVIDENCE_UPDATE,"_meta":{"cowboyGoalTurn":{"turnId":"second","phase":phase,"stopReason":"end_turn"}}});
            let mut rows = fixtures::long_turn(target, true);
            rows.insert(
                1,
                crate::core::Envelope {
                    session_id: target.to_owned(),
                    seq: 0,
                    cmid: None,
                    event: Event::Update {
                        update: goal("active"),
                    },
                },
            );
            if terminal {
                for update in [
                    boundary("started"),
                    json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Native final reply\nSTATUS: done\nEVIDENCE: abc"}}),
                    goal("complete"),
                    boundary("completed"),
                ] {
                    rows.push(crate::core::Envelope {
                        session_id: target.to_owned(),
                        seq: 0,
                        cmid: None,
                        event: Event::Update { update },
                    });
                }
            }
            for (seq, row) in rows.iter_mut().enumerate() {
                row.seq = seq as u64;
            }
            store
                .upsert_event_batch(
                    &rows,
                    &[(target.to_owned(), rows.last().unwrap().seq + 1)].into(),
                )
                .await
                .unwrap();
            store.update_status(target, Status::Running).await.unwrap();
            let loaded = store
                .load_all()
                .await
                .unwrap()
                .into_iter()
                .find(|row| row.meta.id == target)
                .unwrap();
            assert!(!loaded.reached_start);
            fixtures::restore_loaded(&state.hub, loaded);
            if !terminal {
                // Restore has no surviving runtime until its Machine
                // snapshot arrives; simulate that reconciliation here.
                assert!(
                    state
                        .hub
                        .accept_runtime_snapshot(&fixtures::worker(target, "running"), false)
                );
                state.hub.set_status(target, Status::Running, None);
            }
            let mut record = old_record(target);
            record.kind = "create".into();
            let evidence = pending::GoalWatch::new(state, &record)
                .resolve(state, &record)
                .await
                .unwrap();
            if terminal {
                assert!(matches!(evidence.progress, PromptProgress::Finished { .. }));
                assert_eq!(
                    evidence.summary.unwrap().final_text,
                    "Native final reply\nSTATUS: done\nEVIDENCE: abc"
                );
                let ActiveRecovery::Terminal(result) =
                    recover_active(state, &record, RUNTIME_RECONCILIATION_MACHINE_ABSENCE_LIMIT)
                        .await
                else {
                    panic!("completed goal must settle after restart");
                };
                assert!(
                    json!(result)["text"]
                        .as_str()
                        .unwrap()
                        .contains("Native final reply")
                );
            } else {
                assert_eq!(evidence.progress, PromptProgress::Running);
                assert!(matches!(
                    recover_active(state, &record, RUNTIME_RECONCILIATION_MACHINE_ABSENCE_LIMIT)
                        .await,
                    ActiveRecovery::Rearmed
                ));
                assert!(state.peer_watches.has_open_watch_for_target(target));
            }
        }
    }

    #[tokio::test]
    async fn sol_slots_restart_holds_three_open_watches_before_and_after_rearming() {
        let fixture = fixtures::fixture().await;
        let state = &fixture.state;
        let parent = fixture.add("planner", "claude-code", false).await;
        state
            .hub
            .set_config_preference("planner", "model".into(), json!("opus"))
            .unwrap();
        super::super::super::sol_delegation::seed_legacy_setting(state, "planner", true).await;
        let store = state.store.as_ref().unwrap();
        for target in ["executor-1", "executor-2", "executor-3"] {
            fixture.add(target, "codex", false).await;
            state.hub.set_setting(
                format!(
                    "{}{target}",
                    crate::core::settings_keys::DELEGATION_TASK_PREFIX
                ),
                json!({"planner":"planner","task_id":target}),
            );
            state.hub.set_status(target, Status::Busy, None);
            state.hub.submit(
                target,
                "brief".into(),
                vec![],
                Some("brief".into()),
                &crate::prompt_origin::RequestCaller::Person,
            );
            store.insert_peer_watch(&old_record(target)).await.unwrap();
        }
        let fourth = || gate::reserve(state, &parent, "codex", "codex/sol-6-2-medium");
        assert!(
            matches!(fourth().await, Err(value) if value["error"] == "sol_executors_busy"),
            "the startup grace must not expose false capacity"
        );
        let rows = store
            .peer_watches_before_generation(&GENERATION)
            .await
            .unwrap();
        for record in rows {
            assert!(matches!(
                recover_active(state, &record, RUNTIME_RECONCILIATION_MACHINE_ABSENCE_LIMIT).await,
                ActiveRecovery::Rearmed
            ));
            assert_eq!(
                gate::view(state, &parent)["active"],
                3,
                "recovery hold transfers to the live watch without double-counting"
            );
        }
        assert!(matches!(fourth().await, Err(value) if value["error"] == "sol_executors_busy"));
    }

    #[tokio::test]
    async fn sol_refusal_recovery_classifies_the_full_cold_reply_and_its_own_turn_usage() {
        let fixture = fixtures::fixture().await;
        let state = &fixture.state;
        let parent = fixture.add("planner", "claude-code", false).await;
        super::super::super::sol_delegation::seed_legacy_setting(state, "planner", true).await;
        let store = state.store.as_ref().unwrap();
        let usage = crate::agent_model::TurnUsage {
            total_tokens: 50,
            input_tokens: 40,
            output_tokens: 10,
            cached_input_tokens: Some(20),
            uncached_input_tokens: Some(20),
            cache_write_tokens: None,
            reasoning_tokens: Some(3),
        };
        for target in ["refused-1", "refused-2"] {
            fixture.add(target, "codex", false).await;
            state.hub.set_setting(
                format!(
                    "{}{target}",
                    crate::core::settings_keys::DELEGATION_TASK_PREFIX
                ),
                json!({"planner":"planner","task_id":target}),
            );
            let mut rows = fixtures::long_turn(target, true);
            let final_index = rows.len() - 2;
            let final_text = format!(
                "This content was flagged for possible cybersecurity risk.{}",
                "x".repeat(1500)
            );
            rows[final_index].event = Event::Update {
                update: json!({
                    "sessionUpdate":"agent_message_chunk","content":{"type":"text","text":final_text}
                }),
            };
            rows.last_mut().unwrap().event = Event::TurnEnd {
                stop_reason: "end_turn".into(),
                usage: Some(usage),
            };
            store
                .upsert_event_batch(
                    &rows,
                    &[(target.to_owned(), rows.last().unwrap().seq + 1)].into(),
                )
                .await
                .unwrap();
            let resolved = resolve_prompt_progress(state, target, "brief")
                .await
                .unwrap();
            let summary = resolved.summary.as_ref().unwrap();
            assert_eq!(summary.usage, Some(usage));
            assert!(!tail(&summary.final_text).contains("flagged"));
            let record = old_record(target);
            let ActiveRecovery::Terminal(terminal) =
                recover_active(state, &record, RUNTIME_RECONCILIATION_MACHINE_ABSENCE_LIMIT).await
            else {
                panic!("finished refusal must recover");
            };
            let encoded = json!(terminal);
            assert_eq!(encoded["outcome"], "refused");
            assert_eq!(encoded["detail"], "cyber_flag");
            let notice = encoded["text"].as_str().unwrap();
            assert!(notice.contains("do not resend the refused task to Sol"));
            assert_eq!(
                notice.contains("paused policy delegation"),
                target == "refused-2"
            );
            // Re-observing the same recovery result must never add a refusal.
            assert!(matches!(
                recover_active(state, &record, RUNTIME_RECONCILIATION_MACHINE_ABSENCE_LIMIT,).await,
                ActiveRecovery::Terminal(_)
            ));
        }
        let key = format!(
            "{}planner",
            crate::core::settings_keys::SESSION_SOL_DELEGATION_REFUSALS_PREFIX
        );
        let record = store.get_setting(&key).await.unwrap().unwrap();
        assert_eq!(record["refusals"].as_array().unwrap().len(), 2);
        assert_eq!(
            gate::view(state, &parent)["reason"],
            "sol_delegation_paused"
        );
    }

    fn assert_durable_notice(terminal: &Terminal) {
        let Terminal::Notice { key, text, .. } = terminal else {
            panic!("completion notice missing")
        };
        assert_eq!(key, "executor:brief");
        assert!(text.contains("finished the turn for your message brief: end_turn."));
        assert!(text.contains("durable final reply"));
        assert!(text.contains(&format!(
            "Turn facts: {} tool calls.",
            fixtures::LONG_TOOL_COUNT
        )));
        assert!(!text.contains("result is no longer in memory"));
    }

    #[tokio::test]
    async fn peer_watch_recovery_and_live_poll_defer_failed_reads_then_finish_from_store() {
        let fixture = fixtures::fixture().await;
        fixture.add("planner", "codex", false).await;
        fixtures::store_long_turn(&fixture, "executor", true).await;
        let state = &fixture.state;
        state.hub.set_setting(
            format!(
                "{}executor",
                crate::core::settings_keys::DELEGATION_TASK_PREFIX
            ),
            json!({"task_id":"build"}),
        );
        let record = old_record("executor");
        let store = state.store.as_ref().unwrap();
        // A missing table in this private fixture represents a transient
        // durable read failure, while the Hub cannot see the prompt's echo.
        store
            .execute_for_test("ALTER TABLE events RENAME TO unavailable_events")
            .await
            .unwrap();
        assert!(matches!(
            recover_active(state, &record, RUNTIME_RECONCILIATION_MACHINE_ABSENCE_LIMIT).await,
            ActiveRecovery::Deferred
        ));
        let mut watch = Watch {
            record,
            grace: None,
        };
        let registration =
            registry::Registration::new(state.clone(), reserve().unwrap().unwrap(), &watch);
        let mut inline = None;
        let mut live = Box::pin(watch_prompt(
            state,
            &registration,
            &mut watch,
            DeadlineClock::now() + Duration::from_secs(30),
            true,
            &mut inline,
        ));
        assert!(
            tokio::time::timeout(POLL + Duration::from_millis(500), &mut live)
                .await
                .is_err()
        );
        assert!(state.peer_watches.has_open_watch_for_target("executor"));
        store
            .execute_for_test("ALTER TABLE unavailable_events RENAME TO events")
            .await
            .unwrap();
        let settled = tokio::time::timeout(POLL * 3, live).await.unwrap();
        assert_durable_notice(&settled.terminal);
        // The open registration now transfers to settlement only after
        // the terminal outcome has been captured durably.
        assert!(state.peer_watches.has_open_watch_for_target("executor"));
        drop(registration);
        assert!(!state.peer_watches.has_open_watch_for_target("executor"));
        let ActiveRecovery::Terminal(terminal) = recover_active(
            state,
            &watch.record,
            RUNTIME_RECONCILIATION_MACHINE_ABSENCE_LIMIT,
        )
        .await
        else {
            panic!("finished watch did not recover its completion")
        };
        assert_durable_notice(&terminal);
    }

    #[test]
    fn peer_watch_recovery_respects_evidence_and_original_deadline() {
        use PromptProgress as P;
        let age = Duration::from_secs(12);
        for (progress, ran) in [(P::Queued, false), (P::Running, true)] {
            assert_eq!(
                restart_action(progress, age),
                RestartAction::Watch {
                    remaining: MAX_WATCH - age,
                    ran,
                }
            );
        }
        let finished = P::Finished {
            stop_reason: "end_turn".into(),
            echo_seq: 7,
        };
        assert_eq!(
            restart_action(finished.clone(), age),
            RestartAction::Finished(Outcome::Finished {
                stop_reason: "end_turn".into(),
                echo_seq: 7,
            })
        );
        for progress in [
            P::Queued,
            P::Running,
            finished,
            P::Unknown,
            P::Stopped(Status::Crashed),
            P::Gone,
        ] {
            let code = progress.code();
            assert_eq!(
                restart_action(progress, MAX_WATCH),
                RestartAction::Unknown(code)
            );
        }
        assert_eq!(
            restart_action(P::Unknown, age),
            RestartAction::Unknown("unknown")
        );
        assert_eq!(
            restart_action(P::Stopped(Status::Crashed), age),
            RestartAction::Finished(Outcome::Stopped(Status::Crashed))
        );
        assert_eq!(
            restart_action(P::Gone, age),
            RestartAction::Finished(Outcome::Gone)
        );
    }

    #[tokio::test(start_paused = true)]
    async fn peer_watch_recovery_retry_is_bounded_and_stops_on_shutdown() {
        let (stop, shutdown) = tokio::sync::watch::channel(false);
        let mut delay = POLL;
        assert!(backoff(&shutdown, &mut delay).await);
        assert_eq!(delay, POLL * 2);
        delay = MAX_RETRY_DELAY;
        assert!(backoff(&shutdown, &mut delay).await);
        assert_eq!(delay, MAX_RETRY_DELAY);
        stop.send(true).unwrap();
        assert!(!backoff(&shutdown, &mut delay).await);
    }

    #[test]
    fn peer_watch_waits_for_a_reconciling_runtime_only_before_expiry() {
        assert!(waits_for_runtime(
            &PromptProgress::Unknown,
            Duration::from_secs(11),
            true
        ));
        assert!(!waits_for_runtime(
            &PromptProgress::Unknown,
            Duration::from_secs(11),
            false
        ));
        assert!(!waits_for_runtime(
            &PromptProgress::Unknown,
            MAX_WATCH,
            true
        ));
        assert!(!waits_for_runtime(
            &PromptProgress::Finished {
                stop_reason: "end_turn".into(),
                echo_seq: 7
            },
            Duration::ZERO,
            true
        ));
    }

    #[test]
    fn peer_watch_recovery_refuses_a_recycled_session_id() {
        let mut record = Watch::new(
            "planner".into(),
            None,
            "executor".into(),
            "prompt".into(),
            false,
        )
        .record;
        record.sender_created_at_ms = Some(1_000);
        record.target_created_at_ms = Some(2_000);
        assert!(matches_session_births(
            &record,
            (Some(1_000), Some(2_000)),
            true
        ));
        // The ids and owner are unchanged. Only the creation time differs.
        assert!(!matches_session_births(
            &record,
            (Some(3_000), Some(2_000)),
            true
        ));
        assert!(!matches_session_births(
            &record,
            (Some(1_000), Some(3_000)),
            true
        ));
        assert!(!matches_session_births(&record, (Some(1_000), None), true));
        assert!(matches_session_births(&record, (Some(1_000), None), false));
    }

    #[test]
    fn peer_watch_catch_up_names_the_prompt_and_current_state() {
        let record = Watch::new(
            "planner".into(),
            None,
            "executor".into(),
            "prompt".into(),
            false,
        )
        .record;
        assert_eq!(
            catch_up_text(&record, " (Build export)", "unknown"),
            "[Matrix] Controller restarted while watching your message prompt to session executor (Build export); current state: unknown. Inspect it with matrix_read: matrix.sessions.history(\"executor\",{limit:6,chars:2000}) before deciding whether to follow up."
        );
    }
}
