//! A timer is attached to exactly one draft revision. Admission of a prompt
//! consumes that revision and the timer in the same ledger transaction.
use super::*;
use axum::{Extension, Json, Router, http::StatusCode, routing::post};
use rusqlite::{OptionalExtension, Transaction};
use sha2::{Digest, Sha256};

pub(super) fn install(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS draft_timers(
        session TEXT NOT NULL,id TEXT NOT NULL,revision INTEGER NOT NULL,due INTEGER NOT NULL,
        schedule BLOB NOT NULL,operation TEXT NOT NULL,account TEXT NOT NULL,
        PRIMARY KEY(session,id)) STRICT;
        CREATE INDEX IF NOT EXISTS timers_due ON draft_timers(account,due);
        CREATE TABLE IF NOT EXISTS draft_timer_ops(
        session TEXT NOT NULL,operation TEXT NOT NULL,digest BLOB NOT NULL,
        PRIMARY KEY(session,operation)) STRICT;",
    )?;
    Ok(())
}

pub(super) fn permitted(service: &Joined, reg: &Registration) -> Result<()> {
    ensure!(
        reg.owner.signed_in()
            && !service.person_only(&reg.provider, Some(&reg.digest))
            && matches!(
                service.provider_kinds.get(&reg.digest),
                Some(ProviderKind::Codex | ProviderKind::Antigravity | ProviderKind::Claude)
            ),
        "unavailable"
    );
    service.check_provider(reg)
}

impl Joined {
    pub(super) fn time_draft(
        &self,
        who: Caller,
        q: TimeDraft,
        order: Option<&control::Order>,
    ) -> Result<Stored> {
        let s = &q.session;
        ensure!(
            !self.db.needs_review() && self.owns_session(who, s),
            "unavailable"
        );
        let reg = self.registration(s)?;
        let digest = Sha256::digest(serde_json::to_vec(&q)?);
        let receipt = || Stored {
            trash_version: None,
            tag: StoredTag::Stored,
            session: s.clone(),
            operation: q.operation.clone(),
        };
        let known = |tx: &rusqlite::Transaction<'_>| -> Result<bool> {
            if let Some(old) = tx
                .query_row(
                    "SELECT digest FROM draft_timer_ops WHERE session=? AND operation=?",
                    (s, &q.operation),
                    |r| r.get::<_, Vec<u8>>(0),
                )
                .optional()?
            {
                ensure!(old[..] == digest[..], "operation conflict");
                return Ok(true);
            }
            Ok(false)
        };
        if self.db.read_with(known)? {
            return Ok(receipt());
        }
        let id = q.draft.as_ref().map_or(&q.operation, |m| &m.id);
        let account = reg.account().unwrap_or(&self.original);
        let more = if let Some(plan) = &q.schedule {
            permitted(self, &reg)?;
            ensure!(
                plan.delivery != DraftDelivery::Front || self.offers.send_first,
                "front unavailable"
            );
            let text = q.text.clone().context("missing text")?;
            self.check_text(&reg, &text)?;
            if order.is_some() {
                self.check_agent_text(&reg, &text)?;
            }
            let request = Request::SaveDraft(SaveDraft {
                tag: SaveDraftTag::SaveDraft,
                session: s.clone(),
                operation: q.operation.clone(),
                draft: q.draft.clone(),
                text: text.clone(),
                content: q.content.clone(),
            });
            request
                .validate()
                .map_err(|_| anyhow::anyhow!("invalid draft"))?;
            Some(
                self.prepare_more(&reg.owner, &request)?
                    .unwrap_or(uploads::More {
                        text,
                        content: None,
                    }),
            )
        } else {
            ensure!(
                q.draft.is_some() && q.text.is_none() && q.content.is_none(),
                "invalid cancellation"
            );
            None
        };
        self.db.write_with(|tx| {
            if known(tx)? {
                return Ok(());
            }
            shelved::open(tx, s)?;
            ensure!(!manage::resting(tx, s)?, "unavailable");
            if let (Some(body), Some(plan)) = (&more, &q.schedule) {
                let revision = if let Some(mark) = &q.draft {
                    drafts::change(tx, s, mark, Some(body))?;
                    mark.revision + 1
                } else {
                    drafts::keep(tx, s, id, body)?;
                    1
                };
                let mut bytes = [0; 16];
                ids::fill(&mut bytes).map_err(|_| anyhow::anyhow!("timer unavailable"))?;
                // A late arrival can have a deadline after this boot. Keep that
                // distinction in the private timer number, also across a move.
                let prefix = if plan.fire_at_ms <= (self.now)() {
                    "timer-late-"
                } else {
                    "timer-"
                };
                let op = format!("{prefix}{:032x}", u128::from_le_bytes(bytes));
                tx.execute(
                    "INSERT OR REPLACE INTO draft_timers VALUES(?,?,?,?,?,?,?)",
                    (
                        s,
                        id,
                        revision,
                        plan.fire_at_ms,
                        serde_json::to_vec(plan)?,
                        op,
                        account,
                    ),
                )?;
            } else {
                let mark = q.draft.as_ref().context("missing draft")?;
                ensure!(!accepted(tx, s, &mark.id)?, ACCEPTED);
                cancel(tx, s, mark)?;
            }
            tx.execute(
                "INSERT INTO draft_timer_ops VALUES(?,?,?)",
                (s, &q.operation, &digest[..]),
            )?;
            control::Order::also(order, tx, self, s)
        })?;
        self.changed(s);
        self.wake_dispatch();
        Ok(receipt())
    }

    pub(crate) fn timer_routes(&self, enabled: bool) -> Router {
        if !enabled {
            return Router::new();
        }
        let service = self.clone();
        Router::new().route(
            "/v1/drafts/time",
            post(
                move |Extension(w): Extension<Caller>, Json(q): Json<TimeDraft>| async move {
                    tasks::blocking(move || service.time_draft(w, q, None))
                        .await
                        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
                        .map(Json)
                        .map_err(shelved::conflict)
                },
            ),
        )
    }

    // One dispatch loop per account. Skip the backlog during its wait so
    // a timer that falls due while running still leaves on time.
    pub(super) async fn fire_due(&self, started: u64) -> Result<()> {
        let now = (self.now)();
        let ready = self.paid_ready.lock().unwrap().clone();
        let online = ready.is_some_and(|check| check(None));
        let due = self.db.read_with(|tx| {
            let catch_up = online && gap_elapsed(tx, &self.scope, now)?;
            let first = if catch_up {
                0
            } else {
                started.saturating_add(1)
            };
            let mut stmt = tx.prepare(
                "SELECT session,id,revision,operation,schedule,body,
                        due<=?4 OR operation GLOB 'timer-late-*' AS overdue
                 FROM draft_timers JOIN service_drafts USING(session,id,revision)
                 WHERE account=?1 AND due BETWEEN ?2 AND ?3 AND body IS NOT NULL
                   AND (?5 OR NOT overdue)
                   AND NOT EXISTS(SELECT 1 FROM service_trash WHERE session=draft_timers.session)
                   AND EXISTS(SELECT 1 FROM service_sessions WHERE session=draft_timers.session)
                 ORDER BY due,draft_timers.rowid LIMIT 32",
            )?;
            let rows = stmt.query_map((&self.scope, first, now, started, catch_up), |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    DraftMark {
                        id: r.get(1)?,
                        revision: r.get(2)?,
                    },
                    r.get::<_, String>(3)?,
                    r.get::<_, Vec<u8>>(4)?,
                    r.get::<_, Vec<u8>>(5)?,
                    r.get::<_, bool>(6)?,
                ))
            })?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })?;
        let mut fired = false;
        for (session, mark, operation, schedule, body, overdue) in due {
            if overdue && fired {
                continue;
            }
            let sent = self
                .fire_one(&session, &mark, operation, &schedule, &body)
                .await;
            match self.apart(&session, "timers", sent) {
                Some(true) => {
                    fired = true;
                    continue;
                }
                Some(false) => {}
                // Nothing was sent or refused. The next pass tries again.
                None => continue,
            }
            // No repeat after a refusal. Only park the exact revision we read.
            let parked = self.db.write_with(|tx| {
                if manage::trashed(tx, &session)?.is_none() && timed(tx, &session, &mark)? {
                    cancel(tx, &session, &mark)?;
                }
                Ok(())
            });
            self.apart(&session, "timers", parked);
            self.changed(&session);
        }
        Ok(())
    }

    async fn fire_one(
        &self,
        session: &str,
        mark: &DraftMark,
        operation: String,
        schedule: &[u8],
        body: &[u8],
    ) -> Result<bool> {
        // An appointment that cannot be read never can be.
        let (Ok(plan), Ok(body)) = (
            serde_json::from_slice::<DraftSchedule>(schedule),
            serde_json::from_slice::<uploads::More>(body),
        ) else {
            eprintln!("Dispatch dropped an unreadable appointment of {session}");
            return Ok(false);
        };
        let reg = self.registration(session)?;
        let request = Request::Prompt(Prompt {
            wrap: None,
            held: None,
            pause_mark: None,
            own_holds: None,
            tag: PromptTag::Prompt,
            session: session.into(),
            operation,
            text: body.text,
            content: body.content,
            after_stop: None,
            draft: Some(mark.clone()),
            front: (plan.delivery == DraftDelivery::Front).then_some(true),
        });
        if permitted(self, &reg).is_ok()
            && self.owns(session)?
            && matches!((self.gate)(session), StartGate::Open)
            && request.validate().is_ok()
            && let Ok(_submission) = self.entering(&reg.owner, &request)
        {
            return match Box::pin(self.execute_here(reg.owner, &request)).await {
                Ok(_) => Ok(true),
                // The storage gave no answer. The operation is the same again.
                Err(e) if e.is::<rusqlite::Error>() => Err(e),
                Err(_) => Ok(false),
            };
        }
        Ok(false)
    }
}

/// An elapsed appointment stays on the draft, including its original time
/// and delivery choice. Restore is never permission to send it late. Park
/// the dispatch index even for a restart that slept through the deadline.
pub(super) fn restored(tx: &Transaction<'_>, session: &str, now: u64) -> Result<()> {
    // Invalidate a due revision already read before the Trash move.
    let missed = tx.execute(
        "UPDATE service_drafts SET revision=revision+1 WHERE session=? AND
         (id,revision) IN (SELECT id,revision FROM draft_timers WHERE session=? AND due<=?)",
        (session, session, now),
    )?;
    let parked = tx.execute(
        "UPDATE draft_timers SET due=?,revision=revision+1 WHERE session=? AND due<=?",
        (i64::MAX, session, now),
    )?;
    ensure!(missed == parked, "scheduled draft changed");
    Ok(())
}

/// In a copy of a lost service, which can have sent any of them. The time stays
/// on the draft and is over. A person sends it or sets another one.
pub(super) fn park(tx: &Transaction<'_>) -> Result<()> {
    tx.execute(
        "UPDATE service_drafts SET revision=revision+1 WHERE EXISTS(SELECT 1 FROM draft_timers t
         WHERE t.session=service_drafts.session AND t.id=service_drafts.id AND t.revision=service_drafts.revision)",
        [],
    )?;
    tx.execute(
        "UPDATE draft_timers SET due=?,revision=revision+1",
        [i64::MAX],
    )?;
    Ok(())
}

pub(super) fn timed(tx: &Transaction<'_>, s: &str, m: &DraftMark) -> Result<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM draft_timers WHERE session=? AND id=? AND revision=?)",
        (s, &m.id, m.revision),
        |r| r.get(0),
    )?)
}
fn cancel(tx: &Transaction<'_>, s: &str, m: &DraftMark) -> Result<()> {
    let key = (s, &m.id, m.revision);
    ensure!(
        tx.execute(
            "DELETE FROM draft_timers WHERE session=? AND id=? AND revision=?",
            key
        )? == 1,
        "changed"
    );
    ensure!(tx.execute("UPDATE service_drafts SET revision=revision+1 WHERE session=? AND id=? AND revision=? AND body IS NOT NULL",key)?==1,"changed");
    Ok(())
}

// One private receipt per account, independent of session erasure. No
// session can have this name. Older releases never look up these keys.
fn gap_elapsed(tx: &Transaction<'_>, account: &str, now: u64) -> Result<bool> {
    const GAP_MS: u64 = 15_000;
    let last = tx
        .query_row(
            "SELECT digest FROM draft_timer_ops WHERE session='/last-fire' AND operation=?",
            [account],
            |row| row.get::<_, [u8; 8]>(0),
        )
        .optional()?;
    Ok(last.is_none_or(|bytes| now.saturating_sub(u64::from_be_bytes(bytes)) >= GAP_MS))
}

pub(super) const ACCEPTED: &str =
    "Matrix already accepted this draft for sending. Check the queue or conversation.";

// A sent id cannot be reused, even after a move. Unlike a null body (also
// used by removal and moves), this receipt proves prompt admission only.
// The leading slash is outside the public operation alphabet.
pub(super) fn admit(
    tx: &Transaction<'_>,
    s: &str,
    m: &DraftMark,
    id: &str,
    now: u64,
) -> Result<()> {
    if let Some((account, operation)) = tx
        .query_row(
            "SELECT account,operation FROM draft_timers WHERE session=? AND id=? AND revision=?",
            (s, &m.id, m.revision),
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .optional()?
    {
        // A person's Send now also consumes a timed draft, but takes no timer slot.
        if id == command(&operation) {
            tx.execute(
                "INSERT OR REPLACE INTO draft_timer_ops VALUES('/last-fire',?,?)",
                (account, now.to_be_bytes()),
            )?;
        }
        tx.execute(
            "INSERT INTO draft_timer_ops VALUES(?,?,?)",
            (s, format!("/accepted/{}", m.id), &Sha256::digest(id)[..]),
        )?;
    }
    drafts::take(tx, s, m)
}

pub(super) fn accepted(tx: &Transaction<'_>, s: &str, id: &str) -> Result<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM draft_timer_ops WHERE session=? AND operation=?)",
        (s, format!("/accepted/{id}")),
        |r| r.get(0),
    )?)
}
