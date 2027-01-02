//! Owner-approved, read-only jobs. Definitions, due cursors and run receipts
//! live in the same journal as the ordinary session intake.
use super::*;
use AutomationAction as A;
use axum::{
    Extension, Json, Router,
    http::{HeaderMap, StatusCode},
    routing::post,
};
use rusqlite::{OptionalExtension, Transaction};
use sha2::{Digest, Sha256};
mod agent;
mod proposal;
mod schedule;
mod spacing;
pub(super) mod timing;
mod unused;
pub(super) use spacing::StartWait;
pub(super) use unused::UNUSED;
#[cfg(test)]
mod tests;

pub(super) fn install(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(include_str!("schema.sql"))?;
    Ok(())
}
// The earlier opt-in build recorded the approver as the sender. Remove that
// authority even with scheduling switched off. Never replay an old person input.
pub(super) fn isolate_previous(tx: &Transaction<'_>) -> Result<()> {
    timing::stop_unseen(tx)?;
    let mut query = tx.prepare(
        "SELECT r.session,s.registration,r.owner FROM automation_runs r
        JOIN service_sessions s USING(session)
        WHERE CASE WHEN json_valid(CAST(s.registration AS TEXT)) THEN json_type(CAST(s.registration AS TEXT),'$.owner.Person') END IS NOT NULL",
    )?;
    let previous = query
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Vec<u8>>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (session, raw, approver) in previous {
        let mut reg: Registration = serde_json::from_slice(&raw)?;
        reg.owner = Principal::Automation {
            run: session.clone(),
            approver,
        };
        reg.idle_restart = false;
        tx.execute(
            "UPDATE service_sessions SET registration=? WHERE session=?",
            (serde_json::to_vec(&reg)?, &session),
        )?;
        let item = command(&reg.creation);
        tx.execute(
            "UPDATE service_ops SET principal=? WHERE session=? AND id=?",
            (serde_json::to_vec(&reg.owner)?, &session, &item),
        )?;
        tx.execute("UPDATE automation_runs SET state='blocked' WHERE session=?1 AND state IN ('starting','running')
            AND NOT EXISTS(SELECT 1 FROM service_ops WHERE session=?1 AND id=?2 AND attempt IS NOT NULL)", (&session,&item))?;
    }
    Ok(())
}

// Explicit folder placement (including the workspace root) is Take Over.
// This changes only the list. The original receipt still governs dispatch.
pub(super) fn listed(tx: &Transaction<'_>, session: &str) -> Result<Option<(String, String)>> {
    Ok(tx
        .query_row(
            "SELECT title,CASE state WHEN 'launch_unknown' THEN 'unknown' ELSE state END FROM automation_runs WHERE session=?1 AND NOT EXISTS(SELECT 1 FROM service_places WHERE session=?1)",
            [session],
            |r| Ok((r.get(0)?,r.get(1)?)),
        )
        .optional()?)
}
// The purge transaction then removes the run with its session. Keep only
// the consumed slot and operation identity so no retry can run it again.
pub(super) fn forget(tx: &Transaction<'_>, session: &str) -> Result<()> {
    if tx.execute("INSERT INTO automation_spent SELECT owner,id,created,due FROM automation_runs WHERE session=?", [session])? > 0 {
        tx.execute("UPDATE automation_ops SET result=CAST(json_set(CAST(result AS TEXT),'$.runs',json('[]')) AS BLOB)
             WHERE json_extract(CAST(result AS TEXT),'$.runs[0].session')=?", [session])?;
    }
    Ok(())
}

fn random() -> Result<String> {
    let mut bytes = [0; 16];
    ids::fill(&mut bytes).map_err(|_| anyhow::anyhow!("no randomness"))?;
    Ok(format!("{:032x}", u128::from_le_bytes(bytes)))
}
fn digest(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}

impl Joined {
    pub(crate) fn automation_routes(
        &self,
        enabled: bool,
        auth: signin::SignIn,
        owner: String,
    ) -> Router {
        if !enabled {
            return Router::new();
        }
        let service = self.clone();
        Router::new().route(
            "/v1/automations",
            post(
                move |Extension(who): Extension<Caller>,
                      headers: HeaderMap,
                      Json(q): Json<AutomationCommand>| async move {
                    if !matches!(who,Caller::Person{subject} if subject==owner) {
                        return Err(StatusCode::FORBIDDEN);
                    }
                    tasks::blocking(move || {
                        auth.browser_edit(&headers, &owner, |fresh| {
                            if matches!(
                                q.action,
                                A::Challenge
                                    | A::ChallengeReject
                                    | A::ChallengeArchive
                                    | A::ChallengeResume
                                    | A::Archive
                                    | A::Approve
                                    | A::Reject
                                    | A::Resume
                                    | A::Run
                            ) && !fresh()
                            {
                                return Err(StatusCode::PRECONDITION_REQUIRED);
                            }
                            service.automation(&owner, q, fresh).map_err(|e| {
                                // The plan itself is refused, whatever its revision.
                                if e.is::<cron::Refusal>() || e.is::<control::create::No>() {
                                    StatusCode::UNPROCESSABLE_ENTITY
                                } else {
                                    StatusCode::CONFLICT
                                }
                            })
                        })
                    })
                    .await
                    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)??
                    .map(Json)
                },
            ),
        )
    }

    fn automation(
        &self,
        owner: &str,
        q: AutomationCommand,
        fresh: &dyn Fn() -> bool,
    ) -> Result<AutomationResult> {
        ensure!(
            !self.db.needs_review() && self.offers.automations,
            "unavailable"
        );
        if matches!(q.action, A::List | A::Show) {
            return self.db.read_with(|tx| read(tx, owner, &q, fresh()));
        }
        let id = q.id.as_deref().context("missing id")?;
        ensure!(
            id.bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_')),
            "invalid slug"
        );
        let op = q.operation.as_deref().context("missing operation")?;
        let hash = digest(&serde_json::to_vec(&q)?);
        let binding = if q.action == A::Stage {
            let plan = q.plan.as_ref().context("missing plan")?;
            let (provider, service) = self.members.get(&plan.account).context("unknown account")?;
            ensure!(provider == "codex", "unsupported provider");
            timing::check(plan)?;
            Some(service.binding(plan)?)
        } else {
            None
        };
        let result = self.db.write_with(|tx| {
            let now = (self.now)();
            let fresh = fresh();
            if let Some((old, bytes)) = tx
                .query_row(
                    "SELECT digest,result FROM automation_ops WHERE owner=? AND operation=?",
                    (owner, op),
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?)),
                )
                .optional()?
            {
                ensure!(hash == old, "operation conflict");
                let mut saved: AutomationResult = serde_json::from_slice(&bytes)?;
                saved.fresh = fresh;
                return Ok(saved);
            }
            let token = change(tx, owner, id, &q, now, fresh, binding)?;
            let mut reply = read(tx, owner, &q, fresh)?;
            reply.token = token;
            if challenge_for(&q.action).is_none() {
                // A write receipt needs neither prompt text nor past runs.
                reply.plan = None;
                reply.proposed_plan = None;
                reply.runs.truncate(1);
                tx.execute(
                    "INSERT INTO automation_ops VALUES(?,?,?,?)",
                    (owner, op, hash, serde_json::to_vec(&reply)?),
                )?;
            }
            Ok(reply)
        })?;
        for (_, service) in self.members.values() {
            service.wake_dispatch()
        }
        Ok(result)
    }
    fn binding(&self, p: &AutomationPlan) -> Result<String> {
        Ok(timing::stored(p, self.approved_against(p)?)?.1)
    }
    /// The digest of everything that an approval depends on beside the plan.
    fn approved_against(&self, p: &AutomationPlan) -> Result<String> {
        let project = self
            .projects
            .as_ref()
            .and_then(|m| m.get(&p.project))
            .context("unknown project")?;
        let pin = self.catalog.pin("codex")?;
        ensure!(
            self.scope == p.account
                && project.machine == p.machine
                && self.access_modes
                && self.provider_kinds.get(pin.digest()) == Some(&ProviderKind::Codex)
                && !self.person_only_account("codex")
                && (p.preset.is_none() || self.session_options),
            "unknown placement"
        );
        ensure!(
            !p.title.trim().is_empty()
                && !p.text.trim().is_empty()
                && !p.text.trim_start().starts_with('/')
                && (p.every_ms == 0 || (60_000..=31_536_000_000).contains(&p.every_ms))
                && p.window_ms <= 604_800_000,
            "invalid plan"
        );
        Ok(digest(&serde_json::to_vec(&(
            self.automation_account
                .as_ref()
                .context("account unavailable")?,
            &project.source_path,
            pin.digest(),
            (self.first_login)().or_else(|| (self.login_generation)()),
        ))?))
    }
}

/// The model and the effort of a plan with a preset, by name.
fn runs_with(plan: &AutomationPlan) -> Option<String> {
    plan.preset.as_ref()?;
    Some(timing::runs(plan).ok()?.to_string())
}

/// What a person decides about: the plan, and what its preset means now.
fn shown_digest(plan: &AutomationPlan) -> Result<String> {
    let plain = serde_json::to_vec(plan)?;
    Ok(match runs_with(plan) {
        Some(runs) => digest(&serde_json::to_vec(&(plain, runs))?),
        None => digest(&plain),
    })
}

fn read(
    tx: &Transaction<'_>,
    owner: &str,
    q: &AutomationCommand,
    fresh: bool,
) -> Result<AutomationResult> {
    let id = if q.action == A::List {
        None
    } else {
        Some(q.id.as_deref().context("missing id")?)
    };
    let mut stmt=tx.prepare("SELECT id,title,revision,state,due FROM automations WHERE owner=?1 AND (?2 IS NULL OR id=?2) ORDER BY id LIMIT 64")?;
    let mut rows = stmt
        .query_map((owner, id), |r| {
            Ok(AutomationInfo {
                proposal: None,
                id: r.get(0)?,
                title: r.get(1)?,
                revision: r.get(2)?,
                state: r.get(3)?,
                due: r.get(4)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let proposals = tx.table_exists(None, "automation_proposals")?;
    for row in &mut rows {
        if proposals {
            row.proposal = Joined::pending_automation_revision(tx, owner, &row.id)?;
        }
        // The name of the old Matrix for a pause after repeated failures.
        if row.state == "paused"
            && schedule::failing(tx, owner, &row.id, row.revision.saturating_sub(1))?
        {
            row.state = "circuit_open".into();
        }
    }
    let mut result = AutomationResult {
        proposed_plan: None,
        proposed_digest: None,
        runs_a_day: None,
        runs_with: None,
        paused_why: None,
        rows,
        runs: vec![],
        token: None,
        plan: None,
        digest: None,
        fresh,
    };
    if let Some(id) = id {
        let (bytes, binding): (Vec<u8>, String) = tx.query_row(
            "SELECT plan,binding FROM automations WHERE owner=? AND id=?",
            (owner, id),
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let plan = timing::plan(&bytes, &binding)?;
        // Only what is shown says it. A stored answer has no place for it.
        let shown = q.action == A::Show;
        result.runs_a_day = shown.then(|| timing::a_day(&plan, &binding)).flatten();
        if shown {
            result.runs_with = runs_with(&plan);
            if result.rows.first().is_some_and(|r| r.state == "paused") {
                result.paused_why = timing::outdated(&plan, &binding)?;
            }
        }
        result.digest = Some(shown_digest(&plan)?);
        result.plan = Some(plan);
        if result.rows.first().is_some_and(|r| r.proposal.is_some()) {
            let (_, bytes, binding) = proposal::load(tx, owner, id)?.context("missing proposal")?;
            let plan = timing::plan(&bytes, &binding)?;
            result.runs_a_day = shown.then(|| timing::a_day(&plan, &binding)).flatten();
            if shown {
                result.runs_with = runs_with(&plan);
            }
            result.proposed_digest = Some(shown_digest(&plan)?);
            result.proposed_plan = Some(plan);
        }
        let mut runs=tx.prepare("SELECT session,title,revision,created,due,CASE state WHEN 'launch_unknown' THEN 'unknown' ELSE state END,seen,rowid,
            state='failed' AND NOT EXISTS(SELECT 1 FROM service_sessions s WHERE s.session=automation_runs.session)
            FROM automation_runs WHERE owner=?1 AND id=?2 AND (?3 IS NULL OR session=?3) AND rowid<?4 ORDER BY rowid DESC LIMIT 32")?;
        result.runs = runs
            .query_map(
                (owner, id, &q.run, q.before.unwrap_or(i64::MAX as u64)),
                |r| {
                    Ok(AutomationRun {
                        session: r.get(0)?,
                        title: r.get(1)?,
                        revision: r.get(2)?,
                        created: r.get(3)?,
                        due: r.get(4)?,
                        state: r.get(5)?,
                        seen: r.get(6)?,
                        position: r.get(7)?,
                        // Only an account closed to agents fails a run before
                        // it has a session. Later its session has the reason.
                        error: r.get::<_, bool>(8)?.then(|| agent_use::DENIED.into()),
                    })
                },
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
    }
    Ok(result)
}

fn challenge_for(action: &A) -> Option<A> {
    Some(match action {
        A::Challenge => A::Approve,
        A::ChallengeReject => A::Reject,
        A::ChallengeResume => A::Resume,
        A::ChallengeArchive => A::Archive,
        _ => return None,
    })
}

fn transition(action: &A, state: &str) -> Result<&'static str> {
    match (action, state) {
        (A::Approve, "pending") | (A::Resume, "paused") => Ok("active"),
        (A::Reject, "pending") => Ok("rejected"),
        (A::Archive, "pending" | "paused" | "active" | "rejected") => Ok("archived"),
        _ => bail!("unavailable"),
    }
}

// A later writer may already have reserved a revision for a proposal.
// Keep it intact on rollback, even when the page sees only the active plan.
fn next_revision(tx: &Transaction<'_>, owner: &str, id: &str, current: u64) -> Result<u64> {
    let next: u64 = tx.query_row(
        "SELECT max(?3,coalesce(max(revision),0))+1
         FROM automation_revisions WHERE owner=?1 AND id=?2",
        (owner, id, current),
        |row| row.get(0),
    )?;
    ensure!(next <= 9_007_199_254_740_991, "revision limit");
    Ok(next)
}

fn change(
    tx: &Transaction<'_>,
    owner: &str,
    id: &str,
    q: &AutomationCommand,
    now: u64,
    fresh: bool,
    binding: Option<String>,
) -> Result<Option<String>> {
    let key = (owner, id);
    if q.action == A::Seen {
        ensure!(tx.execute("UPDATE automation_runs SET seen=coalesce(seen,?) WHERE owner=? AND id=? AND session=?",(now,owner,id,&q.run))?==1,"missing run");
        return Ok(None);
    }
    ensure!(q.run.is_none() && q.before.is_none(), "invalid command");
    let old = tx
        .query_row(
            "SELECT revision,state,every_ms,binding,plan FROM automations WHERE owner=? AND id=?",
            key,
            |r| {
                Ok((
                    r.get::<_, u64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, u64>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, Vec<u8>>(4)?,
                ))
            },
        )
        .optional()?;
    let (rev, state, every, mut pin, bytes) = old.unwrap_or_default();
    let pending = Joined::pending_automation_revision(tx, owner, id)?;
    let deciding = pending.is_some()
        && matches!(
            q.action,
            A::Challenge | A::ChallengeReject | A::Approve | A::Reject
        );
    ensure!(
        if deciding { pending } else { Some(rev) } == q.expected,
        "stale revision"
    );
    let effective = if deciding { "pending" } else { state.as_str() };
    match q.action {
        A::Stage => {
            let p = q.plan.as_ref().context("missing plan")?;
            // Agent operations have a separate, session-scoped receipt. A page
            // must also resolve any outstanding proposal before replacing it.
            if q.operation.is_none() && matches!(state.as_str(), "active" | "paused") {
                proposal::stage(
                    tx,
                    owner,
                    id,
                    rev,
                    p,
                    binding.as_deref().context("missing binding")?,
                )?;
                return Ok(None);
            }
            ensure!(pending.is_none(), "review the pending proposal first");
            ensure!(
                rev > 0
                    || tx.query_row(
                        "SELECT count(*) FROM automations WHERE owner=?",
                        [owner],
                        |r| r.get::<_, usize>(0)
                    )? < 64,
                "definition limit"
            );
            let next = next_revision(tx, owner, id, rev)?;
            tx.execute("INSERT INTO automations(owner,id,title,revision,state,account,plan,every_ms,window_ms,binding)
            VALUES(?,?,?,?,'pending',?,?,?,?,?) ON CONFLICT(owner,id) DO UPDATE SET title=excluded.title,revision=excluded.revision,state='pending',account=excluded.account,plan=excluded.plan,every_ms=excluded.every_ms,window_ms=excluded.window_ms,binding=excluded.binding,due=NULL,challenge=NULL",
                (owner,id,&p.title,next,&p.account,timing::stored(p,String::new())?.0,p.every_ms,p.window_ms,binding))?;
            tx.execute("INSERT INTO automation_revisions SELECT owner,id,revision,plan,binding FROM automations WHERE owner=? AND id=?",key)?;
        }
        ref action if fresh && challenge_for(action).is_some() => {
            let target = challenge_for(action).context("invalid action")?;
            transition(&target, effective)?;
            let token = random()?;
            tx.execute(
                "UPDATE automations SET challenge=?,expires=?,operation=? WHERE owner=? AND id=?",
                (
                    digest(&serde_json::to_vec(&(target, &token))?),
                    now + 120_000,
                    &q.operation,
                    owner,
                    id,
                ),
            )?;
            return Ok(Some(token));
        }
        A::Approve | A::Reject | A::Resume | A::Archive if fresh => {
            let next = transition(&q.action, effective)?;
            let token = digest(&serde_json::to_vec(&(
                &q.action,
                q.token.as_deref().context("challenge required")?,
            ))?);
            if deciding {
                proposal::decide(tx, owner, id, q, now, rev, &token)?;
                return Ok(None);
            }
            if q.action == A::Archive && pending.is_some() {
                tx.execute(
                    "DELETE FROM automation_proposals WHERE owner=? AND id=?",
                    key,
                )?;
            }
            let due = if next == "active" {
                pin = timing::approve(&timing::plan(&bytes, &pin)?, &pin)?;
                timing::first(every, &pin, now)?
            } else {
                None
            };
            ensure!(tx.execute("UPDATE automations SET state=?,due=?,binding=?,revision=revision+1,challenge=NULL WHERE owner=? AND id=? AND challenge=? AND operation=? AND expires>? AND expires<=?",
                (next,due,pin,owner,id,token,&q.operation,now,now+120_000))?==1,"expired challenge");
        }
        A::Pause if state == "active" => {
            tx.execute("UPDATE automations SET state='paused',due=NULL,challenge=NULL,revision=revision+1 WHERE owner=? AND id=?",key)?;
        }
        A::Run if state == "active" && fresh => {
            ensure!(schedule::enqueue(tx, owner, id, now, None)?, "run limit")
        }
        _ => bail!("unavailable"),
    }
    Ok(None)
}

// Fence the final Machine claim independently of the route that proposed it.
pub(super) fn claim(
    service: &Joined,
    tx: &Transaction<'_>,
    request: &machine_link::Request,
    by: account_authority::By,
    reg: &Registration,
    binding: &machine_link::Session,
) -> Result<()> {
    use machine_link::Action;
    if request.attempt.attempt_id.starts_with(UNUSED) {
        ensure!(
            matches!(request.action, Action::Hibernate) && service.offers.automations,
            "invalid cleanup"
        );
        return unused::claim(tx, reg, binding, &request.attempt.attempt_id);
    }
    if !reg.owner.automated()
        || matches!(
            request.action,
            Action::Cancel | Action::Hibernate | Action::StopSession
        )
    {
        return Ok(());
    }
    let s = &request.attempt.session;
    ensure!(
        by == account_authority::By::Program
            && matches!(request.action, Action::Start | Action::Prompt(_))
            && binding.launch.extensions.is_none()
            && binding.launch.provider == "codex"
            && matches!(&reg.owner, Principal::Automation {run,..} if run == s)
            && request.attempt.epoch == 1,
        machine::Changed("unapproved automation claim")
    );
    // The definition and receipt are read in the same transaction which
    // assigns the attempt, closing the gap after reservation and checkout.
    let approval = service.automation_approval(tx, s)?;
    ensure!(
        approval.refusal.is_none(),
        machine::Changed("automation no longer admitted")
    );
    let prompt = matches!(request.action, Action::Prompt(_));
    ensure!(
        tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM automation_runs r JOIN service_modes m USING(session)
        JOIN service_ops o USING(session)
        WHERE r.session=? AND r.owner=? AND r.account=? AND r.state IN ('starting','running')
        AND m.desired=? AND o.id=? AND o.principal=? AND (NOT ? OR o.attempt=?))",
            (
                s,
                reg.owner.manager(),
                &binding.account,
                json!("read-only").to_string(),
                command(&reg.creation),
                serde_json::to_vec(&reg.owner)?,
                prompt,
                &request.attempt.attempt_id
            ),
            |r| r.get::<_, bool>(0)
        )?,
        machine::Changed("automation no longer admitted")
    );
    Ok(())
}
