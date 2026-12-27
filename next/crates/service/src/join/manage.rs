//! What a person does with a session as a whole. No Pack takes part, so the
//! receipt and the change are one write of this service.
use super::*;
use rusqlite::{OptionalExtension, Transaction};

/// What the service offers a person for every session.
#[derive(Clone, Copy, Default)]
pub(crate) struct Offers {
    pub rename: bool,
}

impl Joined {
    pub(crate) fn with_offers(mut self, offers: Offers) -> Self {
        self.offers = offers;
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
        let by = serde_json::to_vec(&(kind, caller, request))?;
        self.db.write_with(|tx| {
            if let Some(prior) = tx
                .query_row(
                    "SELECT principal FROM service_reviews WHERE session=? AND operation=?",
                    (session, operation),
                    |r| r.get::<_, Vec<u8>>(0),
                )
                .optional()?
            {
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
            tx.execute(
                "INSERT INTO service_reviews VALUES(?,?,?,?)",
                (session, operation, kind, by),
            )?;
            change(tx)
        })?;
        self.changed(session);
        self.wake_dispatch();
        Ok(Response::Stored(Stored {
            tag: StoredTag::Stored,
            operation: operation.clone(),
            session: session.clone(),
        }))
    }

    /// Also a session created by another one: it has no person of its own.
    fn check_person(&self, caller: &Principal, session: &str) -> Result<()> {
        let reg = self.registration(session)?;
        ensure!(
            caller.signed_in() && (caller == &reg.owner || !reg.owner.signed_in()),
            "person required"
        );
        Ok(())
    }

    pub(super) fn rename(&self, caller: &Principal, q: &Rename) -> Result<Response> {
        self.check_person(caller, &q.session)?;
        ensure!(
            self.offers.rename,
            "not accepted: renaming is not available"
        );
        self.store_once(caller, ("rename", &q.operation, &q.session), q, |tx| {
            // The first prompt gives a title only to a session without one.
            tx.execute(
                "INSERT INTO service_activity(session,created,changed,title) VALUES(?,0,0,?)
 ON CONFLICT(session) DO UPDATE SET title=excluded.title",
                (&q.session, &q.title),
            )?;
            Ok(())
        })
    }
}
