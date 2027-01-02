//! What a person does with a session as a whole. No Pack takes part, so the
//! receipt and the change are one write of this service.
use super::*;
use rusqlite::{OptionalExtension, Transaction};
use std::collections::BTreeSet;

/// What the service offers a person for every session.
#[derive(Clone, Default)]
pub(crate) struct Offers {
    pub info: bool,
    pub hibernate: bool,
    pub session_reload: bool,
    pub session_replace: bool,
    pub fork_target: bool,
    pub checkpoint: bool,
    pub delivery_steer: bool,
    pub mute: bool,
    pub folders: bool,
    pub folder_defaults: bool,
    pub trash_children: bool,
    pub folder_trash: bool,
    pub sidebar_detach: bool,
    pub fork: bool,
    pub rename: bool,
    pub trash: bool,
    pub delete_permanently: bool,
    /// Also ends the waiting time of a session in Trash.
    pub empty_trash: bool,
    /// Drafts of a person that belong to no session.
    pub draft_library: bool,
    /// Send one queued prompt now, pause and clear the queue.
    pub queue_control: bool,
    pub queue_lease: bool,
    pub steer_source: bool,
    /// A new prompt before the waiting ones.
    pub send_first: bool,
    pub create_context: bool,
    pub session_login: bool,
    /// Texts a person keeps with the session for every device.
    pub drafts: bool,
    pub delivery_policy: bool,
    pub schedule_draft: bool,
    pub automations: bool,
    /// The next worker starts a new conversation.
    pub clear: bool,
    /// A long conversation that rested too long starts fresh.
    pub renewal: bool,
    /// An agent can read the history of its session.
    pub history_tools: bool,
    /// The commands a worker names.
    pub commands: bool,
    pub usage: bool,
    pub quota: bool,
    /// The calls a session made.
    pub calls: bool,
    pub subagents: bool,
    pub answer_history: bool,
    pub transcript_search: bool,
    pub transcript_follow: bool,
    /// Machines which can search file names.
    pub files: BTreeSet<String>,
    /// Machines which can show directories and files.
    pub tree: BTreeSet<String>,
    /// Machines which can show what a checkout changed.
    pub changes: BTreeSet<String>,
    pub pulls: BTreeSet<String>,
    pub extensions: BTreeSet<String>,
    pub project_checks: BTreeSet<String>,
    pub repository: BTreeSet<String>,
    pub worktrees: BTreeSet<String>,
    pub selection: BTreeSet<String>,
    /// A session may write to others of its owner.
    pub agent_messages: bool,
    pub image_generations: BTreeSet<String>,
    /// A session may publish widgets in its own conversation.
    pub agent_widgets: bool,
    /// Machines whose sessions may write to sessions on every Machine.
    pub reach: BTreeSet<String>,
    /// A session may ask a person for an extension.
    pub installs: bool,
    /// A session may act on others of its owner as a whole.
    pub agent_sessions: bool,
    pub agent_create: bool,
}

#[derive(Clone, Debug)]
pub struct Place {
    pub machine: String,
    pub root: String,
}

pub(super) fn install(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS service_trash(session TEXT PRIMARY KEY,since INTEGER NOT NULL) STRICT;
         CREATE TABLE IF NOT EXISTS service_rest(session TEXT PRIMARY KEY,epoch INTEGER NOT NULL) STRICT;
         CREATE TABLE IF NOT EXISTS service_muted(session TEXT PRIMARY KEY) STRICT;",
    )?;
    Ok(())
}

pub(super) fn trashed(tx: &Transaction<'_>, session: &str) -> Result<Option<u64>> {
    Ok(tx
        .kept_row(
            "SELECT since FROM service_trash WHERE session=?",
            [session],
            |r| r.get(0),
        )
        .optional()?)
}

/// No device is told about such a session.
pub(super) fn muted(tx: &Transaction<'_>, session: &str) -> Result<bool> {
    Ok(tx.kept_row(
        "SELECT EXISTS(SELECT 1 FROM service_muted WHERE session=?)",
        [session],
        |r| r.get(0),
    )?)
}

/// A newer command of anyone takes the wish to hibernate back.
pub(super) fn wanted(tx: &Transaction<'_>, session: &str) -> Result<()> {
    tx.execute(
        "DELETE FROM service_provider_updates WHERE session=? AND started=1",
        [session],
    )?;
    tx.execute("DELETE FROM service_reloads WHERE session=?", [session])?;
    tx.execute("DELETE FROM service_rest WHERE session=?", [session])?;
    Ok(())
}

/// Whether a person asked for the end of this worker while it rests.
pub(super) fn leaving(tx: &Transaction<'_>, session: &str) -> Result<bool> {
    Ok(trashed(tx, session)?.is_some()
        || tx.kept_row(
            "SELECT EXISTS(SELECT 1 FROM service_rest JOIN service_runs USING(session,epoch) WHERE session=?)",
            [session],
            |r| r.get::<_, bool>(0),
        )?)
}

/// Joiners inside a word or an emoji stay allowed.
pub(super) fn readable(title: &str) -> bool {
    let hidden = |c| matches!(c, '\u{200b}'..='\u{200f}' | '\u{2060}'..='\u{2064}' | '\u{feff}');
    !title.contains(|c| matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
        && !title.chars().all(|c| hidden(c) || c.is_whitespace())
}

/// Nothing new goes to the worker of such a session.
pub(super) fn resting(tx: &Transaction<'_>, session: &str) -> Result<bool> {
    Ok(trashed(tx, session)?.is_some() || machine::pending_review(tx, session)?.is_some())
}

impl Place {
    /// The directory of the repository this checkout is, if not all of it.
    /// The Machine makes a checkout under the name of its session.
    pub(super) fn folder(&self, session: &str) -> Option<String> {
        let (_, below) = self.root.split_once(&format!("/{session}/"))?;
        (!below.is_empty()).then(|| below.to_owned())
    }
}

impl Joined {
    pub(crate) fn owns_session(&self, who: Caller, session: &str) -> bool {
        matches!(who, Caller::Person { subject } if self.check_person(&Principal::Person(subject.clone()), session).is_ok())
    }
    pub(crate) fn with_offers(mut self, offers: Offers) -> Self {
        self.offers = offers;
        self
    }

    /// Settings by their configuration names, for the scripted Machine of an
    /// opened test build. It also names a newer installed release, which a real
    /// configuration never does for Claude. No release contains this.
    #[cfg(all(feature = "claude-open", debug_assertions))]
    #[must_use]
    pub fn with_switches(mut self, on: &[&str]) -> Self {
        let has = |name| on.contains(&name);
        self.offers.queue_lease = has("queue_lease");
        self.offers.queue_control = has("queue_control");
        self.offers.session_replace = has("session_replace");
        self.offers.fork = has("session_replace");
        self.offers.fork_target = has("session_replace");
        self.offers.drafts = has("schedule_draft");
        self.offers.schedule_draft = has("schedule_draft");
        self.offers.send_first = has("schedule_draft");
        self.offers.session_reload = has("session_reload") || has("automatic_updates");
        self.offers.hibernate = self.offers.session_reload;
        if has("automatic_updates") {
            self.auto_machine = Some("node".into());
            self.installed_update = Some(("999.0.0".into(), "newer".into()));
        }
        self
    }

    /// The same operation with the same content changes nothing again.
    pub(super) fn store_once(
        &self,
        caller: &Principal,
        (kind, operation, session): (&str, &Id, &Id),
        request: &impl Serialize,
        change: impl FnOnce(&Transaction<'_>) -> Result<()>,
    ) -> Result<Response> {
        ensure!(!self.db.needs_review(), "review required");
        self.db.write_with(|tx| {
            Self::once_in(tx, caller, (kind, operation, session), request, change)
        })?;
        self.changed(session);
        self.wake_dispatch();
        Ok(Response::Stored(Stored {
            tag: StoredTag::Stored,
            operation: operation.clone(),
            session: session.clone(),
            trash_version: None,
        }))
    }

    /// The same as a part of a larger write.
    pub(super) fn once_in(
        tx: &Transaction<'_>,
        caller: &Principal,
        (kind, operation, session): (&str, &Id, &Id),
        request: &impl Serialize,
        change: impl FnOnce(&Transaction<'_>) -> Result<()>,
    ) -> Result<()> {
        let by = serde_json::to_vec(&(kind, caller, request))?;
        ensure!(
            Self::registration_in(tx, session)?.is_some(),
            "unknown session"
        );
        if let Some(prior) = tx
            .query_row(
                "SELECT principal FROM service_reviews WHERE session=? AND operation=?",
                (session, operation),
                |r| r.get::<_, Vec<u8>>(0),
            )
            .optional()?
        {
            receipt::decode(&prior)?;
            ensure!(by == prior, "operation conflict");
            return Ok(());
        }
        ensure!(
            !tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM service_ops WHERE session=? AND id=?)",
                (session, command(operation)),
                |r| r.get::<_, bool>(0)
            )?,
            "operation conflict"
        );
        if !shelved::stays(kind) {
            shelved::open(tx, session)?;
        }
        tx.execute(
            "INSERT INTO service_reviews VALUES(?,?,?,?)",
            (session, operation, kind, by),
        )?;
        change(tx)
    }

    /// Agent sessions have no personal owner. Automation runs retain their approver.
    pub(super) fn person_matches(caller: &Principal, reg: &Registration) -> bool {
        reg.owner.managed_by(caller)
    }

    pub(super) fn check_person(&self, caller: &Principal, session: &str) -> Result<()> {
        let reg = self.registration(session)?;
        ensure!(Self::person_matches(caller, &reg), "person required");
        Ok(())
    }

    /// Paths come only from successful preparations for this person on
    /// this Machine and this source, never from a repository's own list.
    pub(crate) fn worktrees(
        &self,
        caller: &Caller,
        session: &str,
        place: &Place,
    ) -> Result<Vec<String>> {
        if !self.offers.worktrees.contains(&place.machine) {
            return Ok(Vec::new());
        }
        let Caller::Person { subject } = caller else {
            anyhow::bail!("person required")
        };
        let owner = Principal::Person(subject.clone());
        self.db.read_with(|tx| {
            let mut stmt=tx.prepare("SELECT session,cwd FROM service_projects WHERE machine=?1 AND root=(SELECT root FROM service_projects WHERE session=?2) AND cwd IS NOT NULL ORDER BY session=?2 DESC,session LIMIT 501")?;
            let mut rows=stmt.query((&place.machine,session))?;
            let mut paths=Vec::new();
            let mut bytes=0;
            while let Some(row)=rows.next()? {
                let id:String=row.get(0)?;
                let Some(reg)=Self::registration_in(tx,&id)? else { continue; };
                if !reg.owner.managed_by(&owner) { continue; }
                let path:String=row.get(1)?;
                bytes+=serde_json::to_vec(&path)?.len()+1;
                ensure!(bytes<12000 && paths.len()<500,"too many worktrees");
                paths.push(path);
            }
            Ok(paths)
        })
    }

    /// The Machine and checkout this person may look into.
    pub(crate) fn place(
        &self,
        who: Caller,
        session: &str,
        offered: fn(&Offers) -> &BTreeSet<String>,
    ) -> Result<Option<Place>> {
        let Caller::Person { subject } = who else {
            anyhow::bail!("person required")
        };
        self.check_person(&Principal::Person(subject), session)?;
        self.db
            .read_with(|tx| Self::place_in(tx, session, offered(&self.offers)))
    }

    pub(crate) fn automation_session(&self, session: &str) -> Result<bool> {
        Ok(self.registration(session)?.owner.automated())
    }

    pub(super) fn place_in(
        tx: &Transaction<'_>,
        session: &str,
        machines: &BTreeSet<String>,
    ) -> Result<Option<Place>> {
        if machines.is_empty() {
            return Ok(None);
        }
        let (project::Checkout::Ready(root) | project::Checkout::Remote(Some(root))) =
            Self::checkout_in(tx, session)?
        else {
            return Ok(None);
        };
        let machine: String = tx.kept_row(
            "SELECT machine FROM service_projects WHERE session=?",
            [session],
            |r| r.get(0),
        )?;
        let offered = machines.contains(&machine);
        Ok(offered.then_some(Place { machine, root }))
    }

    /// Where the session runs. The rest of its details are in its row.
    pub(super) fn info(&self, caller: &Principal, q: &Info) -> Result<Response> {
        self.check_person(caller, &q.session)?;
        ensure!(
            self.offers.info,
            "not accepted: session info is not available"
        );
        let reg = self.registration(&q.session)?;
        self.db.read_with(|tx| {
            let place = tx
                .query_row(
                    "SELECT machine,root,cwd FROM service_projects WHERE session=?",
                    [&q.session],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            let (machine, source, directory) = place.unwrap_or_default();
            Ok(Response::SessionInfo(SessionInfo {
                tag: InfoTag::Info,
                session: q.session.clone(),
                machine,
                account: reg.account().unwrap_or(&self.original).into(),
                source,
                directory,
            }))
        })
    }

    pub(super) fn rename(&self, caller: &Principal, q: &Rename) -> Result<Response> {
        self.rename_with(caller, q, None)
    }

    /// With the receipt of the session that asked for it.
    pub(super) fn rename_with(
        &self,
        caller: &Principal,
        q: &Rename,
        order: Option<&control::Order>,
    ) -> Result<Response> {
        self.check_person(caller, &q.session)?;
        ensure!(
            self.offers.rename,
            "not accepted: renaming is not available"
        );
        ensure!(
            readable(&q.title),
            "not accepted: the title has hidden characters only, or changes the text direction"
        );
        let agent = order.map(control::Order::by);
        let by = agent.as_ref().unwrap_or(caller);
        self.store_once(by, ("rename", &q.operation, &q.session), q, |tx| {
            // The first prompt gives a title only to a session without one.
            tx.execute(
                "INSERT INTO service_activity(session,created,changed,title) VALUES(?,0,0,?)
 ON CONFLICT(session) DO UPDATE SET title=excluded.title",
                (&q.session, &q.title),
            )?;
            order.map_or(Ok(()), |order| {
                order.save(tx, self, &q.session, &q.operation, (self.now)())
            })
        })
    }

    pub(super) fn mute(&self, caller: &Principal, q: &Mute) -> Result<Response> {
        self.check_person(caller, &q.session)?;
        ensure!(self.offers.mute, "not accepted: muting is not available");
        self.store_once(caller, ("mute", &q.operation, &q.session), q, |tx| {
            tx.execute(
                if q.muted {
                    "INSERT OR IGNORE INTO service_muted VALUES(?)"
                } else {
                    "DELETE FROM service_muted WHERE session=?"
                },
                [&q.session],
            )?;
            Ok(())
        })
    }

    /// Only marks this worker. The dispatcher ends it the way it ends one that
    /// was idle for long enough, so the next prompt starts it again.
    pub(super) fn hibernate(&self, caller: &Principal, q: &Hibernate) -> Result<Response> {
        self.hibernate_with(caller, q, None)
    }

    /// With the receipt of the session that asked for it.
    pub(super) fn hibernate_with(
        &self,
        caller: &Principal,
        q: &Hibernate,
        order: Option<&control::Order>,
    ) -> Result<Response> {
        if let Some(policy) = &q.automatic {
            return self.set_auto(caller, q, policy, order);
        }
        if let Some(wish) = &q.update {
            return self.request_update(caller, q, wish, order);
        }
        let s = &q.session;
        self.check_person(caller, s)?;
        ensure!(
            if q.reload == Some(true) {
                self.offers.session_reload
            } else {
                self.offers.hibernate
            },
            "not accepted: hibernation is not available"
        );
        let reg = self.registration(s)?;
        let (revision, state) = self.latest(s)?;
        let cursor = &state["cursor"];
        let admitted = q.reload != Some(true) || matches!((self.gate)(s), StartGate::Open);
        let agent = order.map(control::Order::by);
        let by = agent.as_ref().unwrap_or(caller);
        self.store_once(by, ("hibernate", &q.operation, s), q, |tx| {
            Self::check_revision(tx, s, revision)?;
            ensure!(
                q.reload != Some(true) || self.update_plan(tx, s, &reg)?.is_none(),
                "not accepted: confirm the installed release"
            );
            self.check_rest(tx, s, cursor)?;
            shelved::open(tx, s)?;
            ensure!(!resting(tx, s)?, "not accepted: session unavailable");
            let epoch = machine::view(tx, s)?
                .filter(|v| !v.exited && v.binding.worker.is_some() && v.ready.is_some())
                .map(|v| v.binding.epoch)
                .filter(|_| cursor["phase"] == "ready")
                .context("not accepted: the session is not running")?;
            ensure!(
                cursor["queue"] == json!([]),
                "not accepted: prompts are waiting"
            );
            ensure!(
                self.host_idle(&reg),
                "not accepted: this agent cannot continue after hibernation"
            );
            if q.reload == Some(true) {
                ensure!(
                    admitted && !leaving(tx, s)?,
                    "not accepted: cannot restart now"
                );
                tx.execute(
                    "INSERT INTO service_reloads VALUES(?,?,?,?)",
                    (s, epoch, &q.operation, serde_json::to_vec(by)?),
                )?;
            }
            tx.execute(
                "INSERT OR REPLACE INTO service_rest VALUES(?,?)",
                (s, epoch),
            )?;
            order.map_or(Ok(()), |order| {
                order.save(tx, self, s, &q.operation, (self.now)())
            })
        })
    }

    pub(super) fn check_revision(tx: &Transaction<'_>, s: &str, revision: u64) -> Result<()> {
        ensure!(
            tx.query_row(
                "SELECT max(revision)=? FROM log WHERE actor=?",
                (revision, key(s)),
                |r| r.get::<_, bool>(0)
            )?,
            BUSY
        );
        Ok(())
    }

    /// Only marks the session. The dispatcher then ends its idle worker the
    /// way automatic hibernation does, so a prompt can start it again.
    pub(super) fn trash(&self, caller: &Principal, q: &Trash) -> Result<Response> {
        let s = &q.session;
        self.check_person(caller, s)?;
        ensure!(self.offers.trash, "not accepted: Trash is not available");
        let (revision, state) = self.latest(s)?;
        let stored = self.store_once(caller, ("trash", &q.operation, s), q, |tx| {
            self.trash_in(tx, caller, q, revision, &state)
        })?;
        if q.children == Some(true) {
            self.changed("");
        }
        self.trash_dead(caller, q)?;
        let version = self
            .db
            .read_with(|tx| purge::version_of(tx, s, &q.operation))?;
        Ok(match stored {
            Response::Stored(stored) => Response::Stored(Stored {
                trash_version: version,
                ..stored
            }),
            other => other,
        })
    }

    pub(super) fn trash_in(
        &self,
        tx: &Transaction<'_>,
        caller: &Principal,
        q: &Trash,
        revision: u64,
        state: &Value,
    ) -> Result<()> {
        let s = &q.session;
        ensure!(
            q.children != Some(true) || self.offers.trash_children,
            "not accepted: child Trash is unavailable"
        );
        Self::check_revision(tx, s, revision)?;
        // A dead worker has no turn that its end could interrupt.
        if !machine::view(tx, s)?.as_ref().is_some_and(again::dead) {
            self.check_rest(tx, s, &state["cursor"])?;
        }
        again::drop_wish(tx, s)?;
        tx.execute("DELETE FROM service_provider_updates WHERE session=?", [s])?;
        tx.execute("DELETE FROM service_reloads WHERE session=?", [s])?;
        let since = (self.now)();
        if tx.execute(
            "INSERT OR IGNORE INTO service_trash VALUES(?,?)",
            (s, since),
        )? > 0
        {
            purge::moved(tx, s, since, &q.operation)?;
            if q.children == Some(true) {
                self.take_children(tx, caller, s, since)?;
            }
        }
        Ok(())
    }

    /// Takes one move back, as Undo does. It names that move.
    pub(super) fn restore(&self, caller: &Principal, q: &Restore) -> Result<Response> {
        ensure!(
            q.version.is_some(),
            "not accepted: this does not say which move to Trash it takes back, restore it from there"
        );
        self.bring_back(caller, (&q.operation, &q.session), q.version)
    }

    /// The person saw it in Trash and chose Restore there.
    pub(super) fn restore_shown(&self, caller: &Principal, q: &RestoreShown) -> Result<Response> {
        self.bring_back(caller, (&q.operation, &q.session), None)
    }

    fn bring_back(
        &self,
        caller: &Principal,
        (operation, session): (&Id, &Id),
        wanted: Option<u64>,
    ) -> Result<Response> {
        self.check_person(caller, session)?;
        ensure!(self.offers.trash, "not accepted: Trash is not available");
        // The receipt has the form that an older release reads too.
        let plain = Restore {
            tag: RestoreTag::Restore,
            operation: operation.clone(),
            session: session.clone(),
            version: None,
        };
        self.store_once(caller, ("restore", operation, session), &plain, |tx| {
            self.back_in(tx, caller, caller, &plain, wanted)
        })
        .inspect(|_| self.changed(""))
    }

    /// As a part of a larger write, for `owner` and asked for by `by`.
    pub(super) fn back_in(
        &self,
        tx: &Transaction<'_>,
        owner: &Principal,
        by: &Principal,
        plain: &Restore,
        wanted: Option<u64>,
    ) -> Result<()> {
        let (operation, session) = (&plain.operation, &plain.session);
        let intent = if let Some(version) = wanted {
            Request::Restore(Restore {
                version: Some(version),
                ..plain.clone()
            })
        } else {
            Request::RestoreShown(RestoreShown {
                tag: RestoreShownTag::RestoreShown,
                operation: operation.clone(),
                session: session.clone(),
            })
        };
        delivery::bind(tx, session, operation, &delivery::digest(&intent)?, by)?;
        // Remember this operation so its replay cannot restore a later
        // move. Only a session actually in Trash has anything to undo.
        if trashed(tx, session)?.is_none() {
            return Ok(());
        }
        if let (Some(wanted), Some(now)) = (wanted, purge::version(tx, session)?) {
            ensure!(
                wanted == now,
                "not accepted: it was moved to Trash again since then, restore it from there"
            );
        }
        let now = (self.now)();
        trash_family::restore(tx, owner, session, now)?;
        folder_trash::restore_one(tx, session)?;
        tx.execute("DELETE FROM service_trash WHERE session=?", [session])?;
        purge::back(tx, session, now)
    }

    /// The worker that runs now still has work of its own. It writes files
    /// while the session has no turn.
    pub(super) fn background_work(&self, session: &str) -> Result<bool> {
        let known = self
            .runtime
            .lock()
            .unwrap()
            .background
            .get(session)
            .cloned();
        let Some((worker, _)) = known else {
            return Ok(false);
        };
        self.db.read_with(|tx| {
            Ok(tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM service_runs WHERE session=? AND worker=? AND exited=0)",
                (session, worker),
                |r| r.get(0),
            )?)
        })
    }

    /// Refuses what the end of the worker could interrupt or leave unclear.
    pub(super) fn check_rest(&self, tx: &Transaction<'_>, s: &str, cursor: &Value) -> Result<()> {
        let v = machine::view(tx, s)?.filter(|v| !v.exited);
        let active: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM service_cursor WHERE session=? AND active IS NOT NULL)",
            [s],
            |r| r.get(0),
        )?;
        let phase = cursor["phase"].as_str();
        ensure!(
            !active
                && v.as_ref().is_none_or(|v| v.turn.is_none())
                && !matches!(phase, Some("running" | "writing")),
            "not accepted: a turn is running, stop it first"
        );
        if phase == Some("starting") {
            let sent: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM attempts WHERE attempt_id=?)",
                [cursor["attempt_id"].as_str()],
                |r| r.get(0),
            )?;
            ensure!(!sent, "not accepted: the session is starting, retry then");
            return Ok(());
        }
        ensure!(
            phase != Some("uncertain"),
            "not accepted: an outcome is unknown, review it first"
        );
        let Some(v) = v.filter(|v| v.binding.worker.is_some()) else {
            return Ok(());
        };
        let ending: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM service_ends WHERE session=? AND epoch=?)",
            (s, v.binding.epoch),
            |r| r.get(0),
        )?;
        if ending {
            return Ok(());
        }
        ensure!(
            !v.crashed
                && !v.unreachable
                && !v.worker_fault
                && !v.held
                && !v.uncertain_effect
                && !v.missing_conversation(),
            "not accepted: the worker needs a decision, end it first"
        );
        if let Some(reason) = &v.end_refusal {
            bail!("not accepted: {reason}")
        }
        Ok(())
    }

    /// Sessions whose worker still holds a place after a person sent it away.
    pub(super) fn leaving_workers(&self) -> Result<Vec<String>> {
        let rows = self.db.read_with(|tx| {
            let mut q = tx.prepare(
                "SELECT session,EXISTS(SELECT 1 FROM service_trash t WHERE t.session=r.session) FROM service_runs r
 WHERE (EXISTS(SELECT 1 FROM service_trash t WHERE t.session=r.session)
 OR EXISTS(SELECT 1 FROM service_rest q WHERE q.session=r.session AND q.epoch=r.epoch))
 AND r.exited=0 AND NOT EXISTS(
 SELECT 1 FROM service_ends e WHERE e.session=r.session AND e.epoch=r.epoch)",
            )?;
            Ok(q.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<Vec<(String, bool)>>>()?)
        })?;
        // Outside the Trash only who can continue its conversation sleeps.
        Ok(rows
            .into_iter()
            .filter(|(s, trashed)| {
                *trashed || self.registration(s).is_ok_and(|reg| self.host_idle(&reg))
            })
            .map(|(s, _)| s)
            .collect())
    }
}

impl Joined {
    /// A worker replacement, hold or end invalidates the permission to continue.
    pub(crate) fn check_worker(&self, who: &Caller, s: &str) -> Result<Option<String>> {
        let Caller::Person { subject } = who else {
            return Ok(None);
        };
        let reg = self.registration(s)?;
        if reg.owner != Principal::Person(subject.clone()) {
            return Ok(None);
        }
        let lane = self.reader(&reg);
        lane.check_provider(&reg)?;
        if lane.db.needs_review()
            || !lane.owns(s)?
            || !matches!((lane.gate)(s), StartGate::Open)
            || lane.login_block(s, &reg)?.is_some()
            || lane.blocked(s)?
            || lane.pending_end(s)?.is_some()
        {
            return Ok(None);
        }
        lane.db.read_with(|tx| {
            if trashed(tx, s)?.is_some() || resting(tx, s)? {
                return Ok(None);
            }
            let Some(v) = machine::view(tx, s)? else {
                return Ok(None);
            };
            if v.exited
                || v.unreachable
                || v.crashed
                || v.worker_fault
                || v.held
                || v.uncertain_effect
                || v.missing_conversation()
                || v.binding.account != lane.scope
            {
                return Ok(None);
            }
            let Some(policy) = super::check_policy::grant(tx, s, reg.project())? else {
                return Ok(None);
            };
            Ok(v.binding
                .worker
                .map(|w| format!("{}:{w}:{policy}", v.binding.epoch)))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::Place;

    #[test]
    fn worktrees_exclude_another_person_on_the_same_machine_and_source() -> anyhow::Result<()> {
        use super::{Caller, Joined, Journal, Principal, Registration};
        let dir = tempfile::tempdir()?;
        let db = Journal::create(&dir.path().join("db"), &dir.path().join("witness"))?;
        Joined::install_events(&db)?;
        let project = super::project::Project {
            name: "demo".into(),
            machine: "fixture".into(),
            source_path: "/source".into(),
        };
        let mut service = Joined::new(db.clone(), Default::default(), "fixture".into())
            .with_projects(&[project], "fixture");
        db.write_with(|tx| {
            for (id, person) in [("n-a", "one"), ("n-b", "two"), ("n-c", "one")] {
                let reg = Registration {
                    delegation: None,
                    owner: Principal::Person(person.into()),
                    scope: Some("project/fixture/demo".into()),
                    provider: "fixture".into(),
                    digest: "digest".into(),
                    creation: "setup".into(),
                    idle_restart: false,
                };
                tx.execute(
                    "INSERT INTO service_sessions(session,registration) VALUES(?,?)",
                    (id, serde_json::to_vec(&reg)?),
                )?;
                service.pin_project(tx, id, &reg)?;
                tx.execute(
                    "UPDATE service_projects SET cwd=? WHERE session=?",
                    (format!("/trees/{id}"), id),
                )?;
            }
            Ok(())
        })?;
        service.offers.worktrees.insert("fixture".into());
        let paths = |person: &str, session: &str| {
            let caller = Caller::Person {
                subject: person.into(),
            };
            let place = service
                .place(caller.clone(), session, |offers| &offers.worktrees)?
                .unwrap();
            service.worktrees(&caller, session, &place)
        };
        assert_eq!(paths("one", "n-c")?, ["/trees/n-c", "/trees/n-a"]);
        assert_eq!(paths("two", "n-b")?, ["/trees/n-b"]);
        Ok(())
    }

    #[test]
    fn names_the_part_of_the_repository_a_checkout_is() {
        let folder = |root: &str| {
            let place = Place {
                machine: "one".into(),
                root: root.into(),
            };
            place.folder("n-a")
        };
        assert_eq!(folder("/trees/n-a/part/deep").as_deref(), Some("part/deep"));
        for root in ["/trees/n-a", "/trees/n-ab/part", "/source/part"] {
            assert_eq!(folder(root), None, "{root}");
        }
    }
}
