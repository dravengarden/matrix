//! What a session does with another one as a whole: it ends its turn, sends it
//! to sleep, wakes it or moves it to the Trash. Each is what the page does,
//! for the owner of both, with the receipt in the same transaction.
use super::*;

pub const INTERRUPTS: &str = "would_interrupt_caller";
pub const ELSEWHERE: &str = "machine_scope_denied";
pub const PERSON_ONLY: &str = "provider_refused";
const WAITS: &str =
    "not accepted: messages wait there for a person or for the account; nothing was started";
const NO_SLEEP: &str = "not accepted: the session does not sleep, its worker was stopped or never started; a new message starts it";

impl Joined {
    /// The service of the account of this session.
    pub(super) fn lane(&self, session: &str) -> Result<Self> {
        self.select_account(&Request::Hibernate(Hibernate {
            tag: HibernateTag::Hibernate,
            automatic: None,
            update: None,
            reload: None,
            operation: "lane".into(),
            session: session.into(),
        }))
    }

    /// Asks for the end of the turn that runs now. The queue goes on after it.
    pub async fn cancel_turn(&self, session: &str, id: &str, order: &Order) -> Result<()> {
        let service = self.lane(session)?;
        let (_, state) = service.latest(session)?;
        let cursor = &state["cursor"];
        let (Some(prompt), true) = (cursor["current"].as_str(), cursor["stop_id"].is_null()) else {
            return self.keep(order);
        };
        let stop = Request::Stop(Stop {
            tag: StopTag::Stop,
            operation: id.into(),
            session: session.into(),
            prompt: prompt.into(),
            turn_only: Some(true),
        });
        match service.act(session, &stop, order).await {
            // It ended meanwhile.
            Err(error) if error.to_string() == "not running" => self.keep(order),
            other => other,
        }
    }

    /// A command of the owner, asked for by one of their sessions.
    pub(super) async fn act(&self, session: &str, request: &Request, order: &Order) -> Result<()> {
        ensure!(request.validate().is_ok(), INVALID);
        let owner = self.registration(session)?.owner;
        let _guard = self
            .entering(&owner, request)
            .map_err(|_| anyhow::anyhow!(BUSY))?;
        self.accept_all(owner, request, None, None, None, Some(order.clone()))
            .await?;
        Ok(())
    }

    /// `reload`: a new worker of the same release follows.
    pub fn sleep_now(&self, session: &str, id: &str, order: &Order, reload: bool) -> Result<()> {
        let service = self.lane(session)?;
        let wish = Hibernate {
            tag: HibernateTag::Hibernate,
            automatic: None,
            update: None,
            reload: reload.then_some(true),
            operation: id.into(),
            session: session.into(),
        };
        let owner = service.registration(session)?.owner;
        service.hibernate_with(&owner, &wish, Some(order))?;
        Ok(())
    }

    /// Takes a waiting message out of the queue.
    pub async fn withdraw_now(
        &self,
        session: &str,
        id: &str,
        order: &Order,
        prompt: &str,
        to_draft: bool,
    ) -> Result<()> {
        let service = self.lane(session)?;
        let request = Request::Withdraw(Withdraw {
            tag: WithdrawTag::Withdraw,
            operation: id.into(),
            session: session.into(),
            prompt: prompt.into(),
            to_draft: to_draft.then_some(true),
        });
        service.act(session, &request, order).await
    }

    /// Holds the queue until someone resumes it. A pause that stands stays
    /// the one of whoever made it.
    pub fn pause_now(&self, session: &str, id: &str, order: &Order) -> Result<()> {
        ensure!(!self.db.needs_review(), "review required");
        let service = self.lane(session)?;
        ensure!(
            service.offers.queue_control,
            "not accepted: queue control is not available"
        );
        let now = (self.now)();
        let (by, operation, target) = (order.by(), id.to_owned(), session.to_owned());
        self.db.write_with(|tx| {
            order.check(tx, &service, session)?;
            if pausing::mark(tx, session)?.is_none() {
                let wish = pausing::hold(session, id);
                Self::once_in(tx, &by, ("pause", &operation, &target), &wish, |tx| {
                    pausing::set(tx, session, now)
                })?;
            }
            order.receipt(tx, now)
        })?;
        self.changed(session);
        self.wake_dispatch();
        Ok(())
    }

    /// Lets the queue go on, whoever held it. What may have been sent already
    /// waits for a person, as in the old Matrix.
    pub async fn resume_now(&self, session: &str, id: &str, order: &Order) -> Result<()> {
        ensure!(!self.db.needs_review(), "review required");
        let service = self.lane(session)?;
        ensure!(
            service.offers.queue_control,
            "not accepted: queue control is not available"
        );
        let order = Order {
            certain: true,
            ..order.clone()
        };
        let (revision, state) = service.latest(session)?;
        let (by, now) = (order.by(), (self.now)());
        let edited = |tx: &Transaction<'_>| queue_lease::current(tx, session, now);
        let released = pausing::released(&state);
        // The worker holds the prompt. Its command also ends the pause.
        if state["paused_by_stop"] == true || released && service.db.read_with(edited)?.is_none() {
            let resume = Request::Resume(Resume {
                tag: ResumeTag::Resume,
                operation: id.into(),
                session: session.into(),
                pause_mark: None,
            });
            return service.act(session, &resume, &order).await;
        }
        let (operation, target) = (id.to_owned(), session.to_owned());
        self.db.write_with(|tx| {
            order.check(tx, &service, session)?;
            if pausing::mark(tx, session)?.is_some() {
                ensure!(Self::revision_in(tx, session)? == revision, BUSY);
                let wish = pausing::unpause(session, id);
                Self::once_in(tx, &by, ("pause", &operation, &target), &wish, |tx| {
                    if released {
                        // The edit of the queue goes first, then it goes on.
                        ensure!(edited(tx)?.is_some(), BUSY);
                        queue_lease::remember(tx, session)?;
                    }
                    tx.execute("DELETE FROM service_paused WHERE session=?", [session])?;
                    Ok(())
                })?;
            }
            order.receipt(tx, now)
        })?;
        self.changed(session);
        self.wake_dispatch();
        Ok(())
    }

    fn revision_in(tx: &Transaction<'_>, session: &str) -> Result<u64> {
        Ok(tx.query_row(
            "SELECT max(revision) FROM log WHERE actor=?",
            [key(session)],
            |r| r.get(0),
        )?)
    }

    pub fn rename_now(&self, session: &str, id: &str, order: &Order, title: &str) -> Result<()> {
        let service = self.lane(session)?;
        let wish = Rename {
            tag: RenameTag::Rename,
            operation: id.into(),
            session: session.into(),
            title: title.into(),
        };
        ensure!(Request::Rename(wish.clone()).validate().is_ok(), INVALID);
        let owner = service.registration(session)?.owner;
        service.rename_with(&owner, &wish, Some(order))?;
        Ok(())
    }

    /// Opens a file of this session, at a line, in the Review of its person.
    /// The receipt is the only record. The page reads the newest one.
    pub fn show_now(
        &self,
        session: &str,
        order: &Order,
        path: &str,
        line: Option<u64>,
    ) -> Result<()> {
        let service = self.lane(session)?;
        let mut order = order.clone();
        order.receipt["shown"] = json!({"session":session,"path":path,"line":line});
        self.db.write_with(|tx| {
            order.check(tx, &service, session)?;
            ensure!(
                Self::place_in(tx, session, &service.offers.tree)?.is_some(),
                "not accepted: Files are unavailable for this session."
            );
            order.receipt(tx, (self.now)())
        })?;
        self.changed(session);
        Ok(())
    }

    /// The model or the effort from the next message on.
    pub fn choose_now(
        &self,
        session: &str,
        id: &str,
        order: &Order,
        (option, value): (&str, &Value),
    ) -> Result<()> {
        let service = self.lane(session)?;
        let wish = SetOption {
            tag: SetOptionTag::SetOption,
            operation: id.into(),
            session: session.into(),
            option: option.into(),
            value: value.clone(),
        };
        ensure!(Request::SetOption(wish.clone()).validate().is_ok(), INVALID);
        let owner = service.registration(session)?.owner;
        service.store_option_with(&owner, &wish, Some(order))?;
        Ok(())
    }

    /// Takes back what was chosen since the last message.
    pub fn restore_now(&self, session: &str, id: &str, order: &Order) -> Result<()> {
        self.lane(session)?.restore_options(session, id, order)
    }

    /// Starts the worker of a sleeping session without a prompt. It never
    /// lifts a pause and never sends what waits.
    pub async fn wake_now(&self, session: &str, id: &str, order: &Order) -> Result<()> {
        let service = self.lane(session)?;
        let (revision, state) = service.latest(session)?;
        let cursor = &state["cursor"];
        if cursor["phase"] != "cold" {
            return self.keep(order);
        }
        let (asleep, held) = service.db.read_with(|tx| {
            Ok((
                Self::confirmed_idle(tx, session)?,
                pausing::mark(tx, session)?.is_some(),
            ))
        })?;
        ensure!(
            !held && cursor["queue"] == json!([]) && state["paused_by_stop"] != true,
            WAITS
        );
        ensure!(asleep && state["normal_idle"] == true, NO_SLEEP);
        let resume = Request::Resume(Resume {
            tag: ResumeTag::Resume,
            operation: id.into(),
            session: session.into(),
            pause_mark: None,
        });
        let order = Order {
            asleep: Some(revision),
            ..order.clone()
        };
        service.act(session, &resume, &order).await
    }

    /// Moves all of them in one write, or none. Every session takes its
    /// children along, and a folder everything in it.
    pub fn trash_all(
        &self,
        sessions: &[String],
        folders: &[String],
        id: &str,
        order: &Order,
    ) -> Result<()> {
        ensure!(!self.db.needs_review(), "review required");
        let (owner, person) = self.person_of(order)?;
        let mut moves = Vec::new();
        for session in sessions {
            let service = self.lane(session)?;
            let (revision, state) = service.latest(session)?;
            ensure!(service.offers.trash, "not accepted: Trash is not available");
            let q = Trash {
                tag: TrashTag::Trash,
                operation: id.into(),
                session: session.clone(),
                children: Some(true),
            };
            moves.push((service, q, revision, state));
        }
        let by = order.by();
        let change = |tx: &Transaction<'_>| {
            order.sender(tx, self)?;
            let before = gone(tx)?;
            for (service, q, revision, state) in &moves {
                order.check(tx, service, &q.session)?;
                if manage::trashed(tx, &q.session)?.is_some() {
                    continue;
                }
                Self::once_in(tx, &by, ("trash", &q.operation, &q.session), q, |tx| {
                    service.trash_in(tx, &owner, q, *revision, state)
                })?;
            }
            for (n, folder) in folders.iter().enumerate() {
                if tx
                    .prepare("SELECT 1 FROM service_folder_trash WHERE folder=?")?
                    .exists([folder])?
                {
                    continue;
                }
                let revision = folders_now(tx)?;
                let ask = FolderAsk {
                    operation: format!("{id}-{n}"),
                    change: FolderChange::FolderTrash(FolderTrash {
                        tag: FolderTrashTag::FolderTrash,
                        id: folder.clone(),
                        revision,
                        only: None,
                    }),
                };
                self.arrange_in(tx, &person, &ask)?;
            }
            let after = gone(tx)?;
            ensure!(!after.contains(&order.caller), INTERRUPTS);
            self.may_move(tx, order, &owner, after.difference(&before))?;
            order.receipt(tx, (self.now)())
        };
        if folders.is_empty() {
            self.db.write_with(change)?;
        } else {
            self.db.secure_write_with(change)?;
        }
        self.changed("");
        self.wake_dispatch();
        for (service, q, ..) in &moves {
            // The move is done. A worker that is dead already may stay so.
            let _ = service.trash_dead(&owner, q);
        }
        Ok(())
    }

    /// Takes all of them out of the Trash in one write, or none. A session
    /// brings back what went along with it. No worker starts.
    pub fn restore_all(
        &self,
        sessions: &[String],
        folders: &[String],
        id: &str,
        order: &Order,
    ) -> Result<()> {
        ensure!(!self.db.needs_review(), "review required");
        let (owner, person) = self.person_of(order)?;
        ensure!(self.offers.trash, "not accepted: Trash is not available");
        let by = order.by();
        let change = |tx: &Transaction<'_>| {
            order.sender(tx, self)?;
            let before = gone(tx)?;
            for session in sessions {
                order.check(tx, self, session)?;
                let plain = Restore {
                    tag: RestoreTag::Restore,
                    operation: id.into(),
                    session: session.clone(),
                    version: None,
                };
                Self::once_in(
                    tx,
                    &by,
                    ("restore", &plain.operation, session),
                    &plain,
                    |tx| self.back_in(tx, &owner, &by, &plain, None),
                )?;
            }
            for (n, folder) in folders.iter().enumerate() {
                let ask = FolderAsk {
                    operation: format!("{id}-{n}"),
                    change: FolderChange::FolderRestore(FolderRestore {
                        tag: FolderRestoreTag::FolderRestore,
                        id: folder.clone(),
                        revision: folders_now(tx)?,
                        receipt: None,
                    }),
                };
                self.arrange_in(tx, &person, &ask)?;
            }
            let after = gone(tx)?;
            self.may_move(tx, order, &owner, before.difference(&after))?;
            order.receipt(tx, (self.now)())
        };
        if folders.is_empty() {
            self.db.write_with(change)?;
        } else {
            self.db.secure_write_with(change)?;
        }
        self.changed("");
        self.wake_dispatch();
        Ok(())
    }

    /// The person for whom the caller acts.
    pub(super) fn person_of(&self, order: &Order) -> Result<(Principal, Caller)> {
        let owner = self.registration(&order.caller)?.owner;
        let Principal::Person(subject) = &owner else {
            bail!("person required")
        };
        let person = Caller::Person {
            subject: subject.clone(),
        };
        Ok((owner, person))
    }

    /// Everything that a move took along is within reach of the caller.
    pub(super) fn may_move<'a>(
        &self,
        tx: &Transaction<'_>,
        order: &Order,
        owner: &Principal,
        moved: impl Iterator<Item = &'a String>,
    ) -> Result<()> {
        let own = placed(tx, &order.caller)?;
        for session in moved {
            let reg = Self::registration_in(tx, session)?.context("unknown session")?;
            // Children of calls and runs of the same person go along.
            ensure!(works_for(tx, &reg, owner)?, "not accepted: not the owner");
            ensure!(
                !self.person_only(&reg.provider, Some(&reg.digest)),
                PERSON_ONLY
            );
            ensure!(
                reaches(
                    &self.offers.reach,
                    own.as_deref(),
                    placed(tx, session)?.as_deref()
                ),
                ELSEWHERE
            );
        }
        Ok(())
    }
}

/// The file that an agent asked last to show in this session. One row by key.
pub(in crate::join) fn shown(tx: &Transaction<'_>, session: &str) -> Result<Option<ShownFile>> {
    Ok(tx
        .kept_row(
            "SELECT json_extract(receipt,'$.shown.path'),json_extract(receipt,'$.shown.line'),created_ms
             FROM agent_operations INDEXED BY agent_shown
             WHERE json_extract(receipt,'$.shown.session')=? AND json_extract(receipt,'$.shown.session') IS NOT NULL
             ORDER BY rowid DESC LIMIT 1",
            [session],
            |r| {
                Ok(ShownFile {
                    path: r.get(0)?,
                    line: r.get(1)?,
                    revision: r.get(2)?,
                })
            },
        )
        .optional()?)
}

fn gone(tx: &Transaction<'_>) -> Result<BTreeSet<String>> {
    Ok(tx
        .prepare("SELECT session FROM service_trash")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

pub(super) fn folders_now(tx: &Transaction<'_>) -> Result<u64> {
    Ok(tx.query_row(
        "SELECT coalesce(max(revision),0) FROM service_folder_ops",
        [],
        |r| r.get(0),
    )?)
}
