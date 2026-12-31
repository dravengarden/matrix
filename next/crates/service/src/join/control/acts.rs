//! What a session does with another one as a whole: it ends its turn, sends it
//! to sleep, wakes it or moves it to the Trash. Each is what the page does,
//! for the owner of both, with the receipt in the same transaction.
use super::*;

pub(crate) const INTERRUPTS: &str = "would_interrupt_caller";
pub(crate) const ELSEWHERE: &str = "machine_scope_denied";
pub(crate) const PERSON_ONLY: &str = "provider_refused";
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
    pub(crate) async fn cancel_turn(&self, session: &str, id: &str, order: &Order) -> Result<()> {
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

    pub(crate) fn sleep_now(&self, session: &str, id: &str, order: &Order) -> Result<()> {
        let service = self.lane(session)?;
        let wish = Hibernate {
            tag: HibernateTag::Hibernate,
            automatic: None,
            update: None,
            reload: None,
            operation: id.into(),
            session: session.into(),
        };
        let owner = service.registration(session)?.owner;
        service.hibernate_with(&owner, &wish, Some(order))?;
        Ok(())
    }

    /// Starts the worker of a sleeping session without a prompt. It never
    /// lifts a pause and never sends what waits.
    pub(crate) async fn wake_now(&self, session: &str, id: &str, order: &Order) -> Result<()> {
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
    pub(crate) fn trash_all(
        &self,
        sessions: &[String],
        folders: &[String],
        id: &str,
        order: &Order,
    ) -> Result<()> {
        ensure!(!self.db.needs_review(), "review required");
        let owner = self.registration(&order.caller)?.owner;
        let Principal::Person(subject) = &owner else {
            bail!("person required")
        };
        let person = Caller::Person {
            subject: subject.clone(),
        };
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
        let gone = |tx: &Transaction<'_>| -> Result<BTreeSet<String>> {
            Ok(tx
                .prepare("SELECT session FROM service_trash")?
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?)
        };
        let by = Principal::Agent(order.caller.clone());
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
                let revision = tx.query_row(
                    "SELECT coalesce(max(revision),0) FROM service_folder_ops",
                    [],
                    |r| r.get(0),
                )?;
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
            let own = placed(tx, &order.caller)?;
            for session in gone(tx)?.difference(&before) {
                ensure!(*session != order.caller, INTERRUPTS);
                let reg = Self::registration_in(tx, session)?.context("unknown session")?;
                // Children of calls and runs of the same person go along.
                ensure!(works_for(tx, &reg, &owner)?, "not accepted: not the owner");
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
}
