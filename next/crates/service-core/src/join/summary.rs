//! Compact list facts. Keep original text and options in their native rows.
use super::*;
use rusqlite::{OptionalExtension, Transaction};
use sha2::{Digest, Sha256};

// A later rename must not change the receipt for the original Create.
pub(super) fn same_title(tx: &Transaction<'_>, session: &str, title: Option<&str>) -> Result<bool> {
    let digest = tx
        .query_row(
            "SELECT digest FROM service_creation_titles WHERE session=?",
            [session],
            |r| r.get::<_, Vec<u8>>(0),
        )
        .optional()?;
    Ok(digest == title.map(|t| Sha256::digest(t).to_vec()))
}

fn title(input: &a::Input) -> String {
    let a::Input::Message(message) = input else {
        return String::new();
    };
    let Ok(data) = serde_json::from_str::<Value>(&message.payload) else {
        return String::new();
    };
    data["first"]["text"]
        .as_str()
        .or_else(|| data["prompt"]["text"].as_str())
        .and_then(|t| t.trim().lines().next())
        .unwrap_or_default()
        .chars()
        .take(80)
        .collect()
}

pub(super) fn record(
    tx: &Transaction<'_>,
    session: &str,
    now: u64,
    input: Option<&Intake>,
) -> Result<()> {
    let name = if let Some(title) = input.and_then(|i| i.creation_title.as_ref()) {
        tx.execute(
            "INSERT INTO service_creation_titles VALUES(?,?)",
            (session, Sha256::digest(title).to_vec()),
        )?;
        title.clone()
    } else {
        input
            .map(|i| {
                i.more.as_ref().map_or_else(
                    || title(&i.input),
                    |m| {
                        m.text
                            .trim()
                            .lines()
                            .next()
                            .unwrap_or_default()
                            .chars()
                            .take(80)
                            .collect()
                    },
                )
            })
            .unwrap_or_default()
    };
    tx.execute(
        "INSERT INTO service_activity(session,created,changed,title) VALUES(?,?,?,?)
 ON CONFLICT(session) DO UPDATE SET changed=max(changed,excluded.changed),
 title=CASE WHEN title='' THEN excluded.title ELSE title END",
        (
            session,
            if input.is_some_and(|i| i.create) {
                now
            } else {
                0
            },
            now,
            name,
        ),
    )?;
    Ok(())
}

pub(super) fn latest(tx: &Transaction<'_>, session: &str, kind: &str) -> Result<Option<Value>> {
    latest_after(tx, session, kind, 0)
}

fn latest_after(
    tx: &Transaction<'_>,
    session: &str,
    kind: &str,
    position: u64,
) -> Result<Option<Value>> {
    let raw: Option<String> = tx
        .query_row(
            "SELECT e.frame FROM service_frames f INDEXED BY service_frame_kind JOIN transcript_events e USING(session,epoch,seq)
 WHERE f.session=? AND f.kind=? AND f.position>? ORDER BY position DESC LIMIT 1",
            (session, kind, position),
            |r| r.get(0),
        )
        .optional()?;
    Ok(raw
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .map(|mut v| v["frame"]["event"].take()))
}

impl Joined {
    pub(super) fn describe(
        &self,
        row: &mut Summary,
        reg: &Registration,
        listing: bool,
    ) -> Result<()> {
        self.db.read_with(|tx| {
            calls::describe(tx, row)?;
            if let Some(task) = &reg.delegation
                && row.call.is_none()
                && Self::registration_in(tx, &task.planner)?.is_some_and(|p| p.owner == reg.owner)
            {
                row.parent = Some(task.planner.clone());
            }
            if let (Some(parent), Some(call)) = (&row.parent, &mut row.call)
                && matches!(call.notice, CallNotice::Owed | CallNotice::Queued)
            {
                let rt = self.runtime.lock().unwrap();
                call.notice_reason = rt.notice_why.get(parent).map(|why| (*why).into());
            }
            if self.offers.automations
                && row.session.starts_with("n-auto-")
                && let Some((title, state)) = automations::listed(tx, &row.session)?
            {
                row.automation = Some(title);
                row.automation_state = Some(state);
            }
            row.update = self.update_plan(tx, &row.session, reg)?;
            row.automatic = self.auto_policy(tx, &row.session, reg)?;
            row.memory_notice = self.memory_notice(tx, &row.session, reg)?;
            if self.offers.session_login {
                row.login_scope = Some(reg.account().unwrap_or(&self.original).to_owned());
            }
            row.trashed_ms = manage::trashed(tx, &row.session)?;
            row.muted = manage::muted(tx, &row.session)?.then_some(true);
            row.paused = pausing::mark(tx, &row.session)?.map(|_| true);
            if self.offers.delivery_policy {
                row.policy_revision = Some(delivery_policy::read(tx, &row.session)?.revision);
            }
            if self.offers.drafts {
                row.drafts = Some(drafts::changes(tx, &row.session)?);
            }
            self.describe_clear(row, reg);
            fork::describe(tx, row)?;
            let (files, tree) = (&self.offers.files, &self.offers.tree);
            let changes = &self.offers.changes;
            row.files = Self::place_in(tx, &row.session, files)?.map(|_| true);
            if let Some(place) = Self::place_in(tx, &row.session, tree)? {
                row.tree = Some(true);
                row.folder = place.folder(&row.session);
            }
            row.changes = Self::place_in(tx, &row.session, changes)?.map(|_| true);
            if !reg.owner.automated() {
                row.pulls = Self::place_in(tx, &row.session, &self.offers.pulls)?.map(|_| true);
                row.extensions =
                    Self::place_in(tx, &row.session, &self.offers.extensions)?.map(|_| true);
                row.calls = self.offers.calls.then_some(true);
            }
            row.repository =
                Self::place_in(tx, &row.session, &self.offers.repository)?.map(|_| true);
            row.worktree =
                Self::place_in(tx, &row.session, &self.offers.worktrees)?.map(|p| p.root);
            self.describe_commands(tx, row, reg)?;
            self.describe_mode(tx, row, reg)
        })?;
        let session = &row.session;
        let active = self.db.read_with(|tx| {
            let activity = tx.query_row(
                "SELECT created,changed,title FROM service_activity WHERE session=?",
                [session], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            ).optional()?;
            if let Some((created, changed, title)) = activity {
                row.created_ms = created;
                row.changed_ms = changed;
                row.title = title;
            }
            let tail = tx.query_row(
                "SELECT position,changed FROM service_frames WHERE session=? ORDER BY position DESC LIMIT 1",
                [session], |r| Ok((r.get(0)?, r.get(1)?)),
            ).optional()?;
            if let Some((last, changed)) = tail {
                row.last = last;
                row.changed_ms = row.changed_ms.max(changed);
            }
            if let Some(v) = latest_after(tx, session, "context_usage", clearing::position(tx, session)?)? {
                let mut data=json!({"used":v["used"],"size":v["size"]});
                if let Some(at) = v["observed_at_ms"].as_u64().filter(|t| *t > 0 && *t < (1<<53)) {data["observed_at_ms"]=json!(at);}
                row.context=serde_json::from_value(data).ok();
            }
            if let Some(mut v) = latest(tx, session, "config_options")? {
                let mut options = v["options"].take();
                if reg.provider=="grok" && let Some(items)=options.as_array_mut() {
                    items.retain(|o|o["id"]!="mode");
                    for item in items { if item["id"]=="permission_mode"{item["id"]=json!("mode");} }
                }
                self.describe_choices(tx, session, &mut options)?;
                if !options.is_null() && crate::generated::valid_json(&options, 0)
                    && serde_json::to_vec(&options)?.len() <= 8192 {
                    row.options = Some(options);
                }
            }
            Ok(tx.query_row("SELECT active FROM service_cursor WHERE session=?", [session],
                |r| r.get::<_, Option<String>>(0)).optional()?.flatten())
        })?;
        if row.title.is_empty() {
            // Old journals have no wall clock. Retain zero rather than invent a time.
            if row.created_ms == 0
                && let Some(item) = self.db.item(&key(session), &command(&reg.creation))?
            {
                row.title = title(&item.input);
            }
            if row.title.is_empty() {
                row.title = session.clone();
            }
        }
        let mut state = self
            .db
            .read(&key(session), None)?
            .and_then(|t| serde_json::from_str::<Value>(&t.proposal.state).ok())
            .unwrap_or_default();
        self.db
            .read_with(|tx| steer_source::slots(tx, session))?
            .hide(&mut state);
        let cursor = &state["cursor"];
        if row.trashed_ms.is_some() {
            let ((kept, version, waited), root) = self.db.read_with(|tx| {
                Ok((
                    self.describe_trash(tx, session, cursor)?,
                    trash_family::root(tx, session)?,
                ))
            })?;
            row.trash_root = root;
            row.trash_kept = kept.is_some().then_some(true);
            row.trash_kept_reason = kept;
            row.trash_version = version;
            row.trash_waited_ms = waited;
        }
        if row.trashed_ms.is_none() || !self.erases() {
            row.trash_content = None;
        }
        // An End offer never decides what happened to the prompt.
        if row.issue.is_none()
            && cursor["phase"] == "uncertain"
            && cursor["current"].is_string()
            && let Some(id) = cursor["attempt_id"].as_str()
            && !self.delivery_wait(session, id)
            && let Some(v) = self.db.read_with(|tx| machine::view(tx, session))?
            && v.turn.is_none()
            && matches!(
                self.db.attempt(id)?,
                Some((_, _, Some(a::Outcome::Unknown(_))))
            )
        {
            let (kind, reason) = if v.end_refusal.is_some()
                && !self.db.read_with(|tx| self.defer_end(tx, &v, id))?
            {
                (
                    "check",
                    "Prompt delivery unknown. Do not resend. Check for an open question or ask the operator to check the worker before continuing.",
                )
            } else {
                ("delivery", anyway::delivery_reason(&v))
            };
            row.issue = Some(InputIssue {
                input_id: format!("worker:{kind}:{id}"),
                state: IssueState::Held,
                reason: reason.into(),
            });
        }
        row.queued = cursor["queue"].as_array().map_or(0, |q| q.len() as u64);
        row.activity = if cursor["stop_id"].is_string() || self.pending_end(session)?.is_some() {
            Activity::Stopping
        } else if active.is_some()
            || matches!(cursor["phase"].as_str(), Some("running" | "writing"))
        {
            Activity::Busy
        } else if matches!(row.start, Start::Starting(_)) {
            Activity::Starting
        } else {
            Activity::Idle
        };
        // The service currently has permission requests only. Separate user
        // questions are not a supported input.
        if let Some(id) = active {
            for decision in state["decisions"].as_array().into_iter().flatten() {
                if self.open_question(session, &id, decision)? {
                    row.approvals += 1;
                }
            }
        }
        self.describe_again(row, &state)?;
        // Show the effective queue state on first paint. History keeps the
        // two kinds of pause distinct so Resume uses the right command.
        if listing
            && self.offers.queue_control
            && row.activity == Activity::Idle
            && row.queued > 0
            && state["paused_by_stop"] == true
            && cursor["stopped"] == true
        {
            row.paused = Some(true);
        }
        Ok(())
    }
}
