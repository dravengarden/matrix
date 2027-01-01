//! Texts a person keeps with a session. Every device reads the same rows. A
//! row stays behind as a mark once its draft is sent or deleted.
use super::*;
use rusqlite::{OptionalExtension, Transaction};
use uploads::More;

pub(super) const OFF: &str = "not accepted: drafts are not available";
const STALE: &str = "not accepted: this draft was changed, sent or deleted on another device";
const MOST: u64 = 100;

pub(super) fn install(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS service_drafts(session TEXT NOT NULL,id TEXT NOT NULL,revision INTEGER NOT NULL,body BLOB,PRIMARY KEY(session,id)) STRICT;",
    )?;
    Ok(())
}

pub(super) fn keep(tx: &Transaction<'_>, session: &str, id: &str, body: &More) -> Result<()> {
    let count: u64 = tx.query_row(
        "SELECT count(*) + (SELECT count(*) FROM steer_reservations WHERE session=?1 AND body IS NOT NULL)
         FROM service_drafts WHERE session=?1 AND body IS NOT NULL",
        [session],
        |r| r.get(0),
    )?;
    ensure!(
        count < MOST,
        "not accepted: this session has 100 drafts, send or delete one first"
    );
    tx.execute(
        "INSERT INTO service_drafts VALUES(?,?,1,?)",
        (session, id, serde_json::to_vec(body)?),
    )?;
    Ok(())
}

pub(super) fn change(
    tx: &Transaction<'_>,
    session: &str,
    mark: &DraftMark,
    body: Option<&More>,
) -> Result<()> {
    if let Some(more) = body {
        more.present(tx)?;
    }
    if body.is_some() {
        tx.execute(
            "UPDATE draft_timers SET revision=revision+1 WHERE session=? AND id=? AND revision=?",
            (session, &mark.id, mark.revision),
        )?;
    }
    let body = body.map(serde_json::to_vec).transpose()?;
    ensure!(
        tx.execute(
            "UPDATE service_drafts SET revision=revision+1,body=?
 WHERE session=? AND id=? AND revision=? AND body IS NOT NULL",
            (body, session, &mark.id, mark.revision),
        )? == 1,
        STALE
    );
    tx.execute(
        "DELETE FROM draft_timers WHERE session=? AND id=? AND revision=?",
        (session, &mark.id, mark.revision),
    )?;
    Ok(())
}

/// The draft leaves in the write that takes its prompt in.
pub(super) fn take(tx: &Transaction<'_>, session: &str, mark: &DraftMark) -> Result<()> {
    change(tx, session, mark, None)?;
    // A later move back appends the draft to the destination.
    tx.execute(
        "DELETE FROM service_draft_positions WHERE session=? AND id=?",
        (session, &mark.id),
    )?;
    Ok(())
}

/// Grows with every change, so a page reads the drafts again only then.
pub(super) fn changes(tx: &Transaction<'_>, session: &str) -> Result<u64> {
    Ok(tx.query_row(
        "SELECT coalesce(sum(revision),0) +
          coalesce((SELECT revision FROM service_draft_order WHERE session=?1),0)
          FROM service_drafts WHERE session=?1",
        [session],
        |r| r.get(0),
    )?)
}

/// Whether this withdrawn prompt went on as a draft.
pub(super) fn holds(tx: &Transaction<'_>, session: &str, prompt: &str) -> Result<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM service_drafts WHERE session=? AND id=?)",
        (session, prompt),
        |r| r.get(0),
    )?)
}

impl Joined {
    pub(super) fn draft_person(&self, caller: &Principal, session: &str) -> Result<()> {
        self.check_person(caller, session)?;
        ensure!(self.offers.drafts, OFF);
        Ok(())
    }

    pub(super) fn save_draft(
        &self,
        caller: &Principal,
        q: &SaveDraft,
        request: &Request,
        order: Option<&control::Order>,
    ) -> Result<Response> {
        self.draft_person(caller, &q.session)?;
        let body = self.prepare_more(caller, request)?.unwrap_or(More {
            text: q.text.clone(),
            content: None,
        });
        let own = ("save_draft", &q.operation, &q.session);
        let by = order.map(control::Order::by);
        self.store_once(by.as_ref().unwrap_or(caller), own, q, |tx| {
            match &q.draft {
                Some(mark) => change(tx, &q.session, mark, Some(&body)),
                None => {
                    body.present(tx)?;
                    keep(tx, &q.session, &q.operation, &body)
                }
            }?;
            control::Order::also(order, tx, self, &q.session)
        })
    }

    pub(super) fn drop_draft(
        &self,
        caller: &Principal,
        q: &DropDraft,
        order: Option<&control::Order>,
    ) -> Result<Response> {
        self.draft_person(caller, &q.session)?;
        let own = ("drop_draft", &q.operation, &q.session);
        let by = order.map(control::Order::by);
        self.store_once(by.as_ref().unwrap_or(caller), own, q, |tx| {
            take(tx, &q.session, &q.draft)?;
            control::Order::also(order, tx, self, &q.session)
        })
    }

    /// The Pack's own receipt does not name the draft.
    pub(super) fn check_draft_receipt(&self, request: &Request) -> Result<()> {
        let (session, id, left) = match request {
            Request::Prompt(Prompt {
                session,
                draft: Some(mark),
                ..
            }) => (session, &mark.id, true),
            Request::Withdraw(Withdraw {
                session,
                prompt,
                to_draft: Some(true),
                ..
            }) => (session, prompt, false),
            _ => return Ok(()),
        };
        let kept: Option<bool> = self.db.read_with(|tx| {
            Ok(tx
                .query_row(
                    "SELECT body IS NOT NULL FROM service_drafts WHERE session=? AND id=?",
                    (session, id),
                    |r| r.get(0),
                )
                .optional()?)
        })?;
        ensure!(
            kept.is_some_and(|kept| !left || !kept),
            "operation conflict"
        );
        Ok(())
    }

    pub(super) fn drafts(&self, caller: &Principal, q: &Drafts) -> Result<Response> {
        self.draft_person(caller, &q.session)?;
        let after = q.after.as_ref().map_or(0, |c| c.position);
        let rows = self.db.read_with(|tx| {
            if let Some(expected)=q.expected {
                ensure!(changes(tx,&q.session)?==expected, STALE);
            }
            // Rank only the small IDs. New drafts follow the ordered ones in
            // creation order. Pin every page to the revision the caller saw.
            let mut stmt = tx.prepare(
                "WITH ranked AS (
                  SELECT d.id,row_number() OVER (ORDER BY p.rank IS NULL,p.rank,d.rowid) AS position
                  FROM service_drafts d LEFT JOIN service_draft_positions p USING(session,id)
                  WHERE d.session=?1 AND d.body IS NOT NULL)
                 SELECT r.position,d.id,d.revision,d.body,t.schedule,t.due FROM ranked r
                 JOIN service_drafts d ON d.session=?1 AND d.id=r.id
                 LEFT JOIN draft_timers t ON t.session=d.session AND t.id=d.id AND t.revision=d.revision
                 WHERE r.position>?2 ORDER BY r.position LIMIT 33",
            )?;
            Ok(stmt
                .query_map((&q.session, after), |r| {
                    Ok((
                        r.get::<_, u64>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, u64>(2)?,
                        r.get::<_, Vec<u8>>(3)?,
                        r.get::<_, Option<Vec<u8>>>(4)?,
                        r.get::<_, Option<i64>>(5)?,
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?)
        })?;
        let mut budget = crate::MAX_RESPONSE / 2;
        let (mut items, mut next, mut last) = (Vec::new(), None, after);
        for (position, id, revision, body, schedule, due) in rows {
            if items.len() == 32 || (body.len() > budget && !items.is_empty()) {
                next = Some(PageCursor { position: last });
                break;
            }
            budget = budget.saturating_sub(body.len());
            last = position;
            let More { text, content } = serde_json::from_slice(&body)?;
            items.push(Draft {
                missed_in_trash: (due == Some(i64::MAX)).then_some(true),
                schedule: schedule.map(|v| serde_json::from_slice(&v)).transpose()?,
                id,
                revision,
                text,
                content,
            });
        }
        Ok(Response::DraftPage(DraftPage {
            tag: DraftsTag::Drafts,
            session: q.session.clone(),
            items,
            next,
        }))
    }
}
