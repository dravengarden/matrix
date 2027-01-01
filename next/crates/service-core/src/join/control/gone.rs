//! Permanent deletion for a session, as the old Matrix had it: only what lies
//! in the Trash goes, with everything that went there along with it. All of it
//! is within reach of the caller, or nothing goes. The plan of the page decides
//! on the rest, and the receipt is in its transaction.
use super::*;
use crate::generated::{FolderPlan, TrashFolder};
use acts::INTERRUPTS;

const NOT_THERE: &str = "not accepted: Only items in Trash can be deleted permanently";
/// As many as the page deletes in one step.
const MOST: usize = 1000;

/// What stays, and why.
pub type Kept = Vec<(String, String)>;

fn strings(tx: &Transaction<'_>, sql: &str, of: &str) -> Result<Vec<String>> {
    Ok(tx
        .prepare_cached(sql)?
        .query_map([of], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

/// The sessions that went to the Trash with this one and still lie there, and
/// the children of its calls.
const ALONG: &str = "SELECT c.session FROM service_trash_children b
  JOIN service_trash_moves p ON p.version=b.root_version
  JOIN service_trash_moves c ON c.session=b.session AND c.version=b.child_version
  JOIN service_trash t ON t.session=c.session AND t.since=c.since WHERE p.session=?1
  UNION SELECT a.child FROM agent_calls a JOIN service_trash t ON t.session=a.child WHERE a.caller=?1";
const BELOW: &str = "WITH RECURSIVE below(id) AS (SELECT ?1 UNION
  SELECT f.id FROM service_folders f JOIN below b ON f.parent=b.id) SELECT id FROM below";
const FILED: &str =
    "SELECT i.session FROM service_folder_trash_items i JOIN service_trash USING(session)
  WHERE i.folder=?1 AND i.lifted=0
  UNION SELECT p.session FROM service_places p JOIN service_trash USING(session) WHERE p.folder=?1";

impl Joined {
    pub fn deletes_for_good(&self) -> bool {
        self.erases() && self.offers.agent_sessions
    }

    /// Deletes all of it in one write, or says what stays and why.
    pub fn purge_all(
        &self,
        sessions: &[String],
        folders: &[String],
        id: &str,
        order: &Order,
    ) -> Result<Result<(), Kept>> {
        ensure!(!self.db.needs_review(), "review required");
        let (owner, _) = self.person_of(order)?;
        let (plan, folders) = self.db.read_with(|tx| {
            order.sender(tx, self)?;
            let mut all = Vec::new();
            for session in sessions {
                order.check(tx, self, session)?;
                ensure!(manage::trashed(tx, session)?.is_some(), NOT_THERE);
                all.push(session.clone());
            }
            let mut tree = Vec::new();
            for folder in folders {
                for id in strings(tx, BELOW, folder)? {
                    if tree.iter().any(|known: &TrashFolder| *known.id == id) {
                        continue;
                    }
                    let (batch, trashed_ms): (String, u64) = tx
                        .query_row(
                            "SELECT batch,since FROM service_folder_trash WHERE folder=?",
                            [&id],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .optional()?
                        .context(NOT_THERE)?;
                    all.extend(strings(tx, FILED, &id)?);
                    ensure!(tree.len() < MOST, "not accepted: too many folders");
                    tree.push(serde_json::from_value(
                        json!({"id":id,"batch":batch,"trashed_ms":trashed_ms}),
                    )?);
                }
            }
            let mut doomed = BTreeSet::new();
            while let Some(session) = all.pop() {
                if doomed.insert(session.clone()) {
                    ensure!(doomed.len() <= MOST, "not accepted: too many sessions");
                    all.extend(strings(tx, ALONG, &session)?);
                }
            }
            ensure!(!doomed.contains(&order.caller), INTERRUPTS);
            self.may_move(tx, order, &owner, doomed.iter())?;
            let mut plan = BTreeMap::new();
            for session in doomed {
                let moved = purge::version(tx, &session)?.context(NOT_THERE)?;
                // Without a number the plan says that it changed.
                let seen = crate::join::content::version(tx, &session)?.unwrap_or(0);
                plan.insert(session, (moved, seen));
            }
            let folders = (!tree.is_empty())
                .then(|| {
                    anyhow::Ok(FolderPlan {
                        revision: acts::folders_now(tx)?,
                        items: serde_json::from_value(json!(tree))?,
                    })
                })
                .transpose()?;
            Ok((plan, folders))
        })?;
        ensure!(
            !plan.is_empty() || folders.is_some(),
            "not accepted: nothing is named"
        );
        let also = |tx: &Transaction<'_>| {
            order.sender(tx, self)?;
            order.receipt(tx, (self.now)())
        };
        self.erase_for(&owner, id, &plan, folders.as_ref(), &also)
    }

    /// Puts one session that rests into the Trash, and nothing along with it.
    /// It has no receipt: the deletion after it has.
    pub fn trash_alone(&self, session: &str, id: &str, order: &Order) -> Result<()> {
        ensure!(!self.db.needs_review(), "review required");
        let (owner, _) = self.person_of(order)?;
        let service = self.lane(session)?;
        ensure!(service.offers.trash, "not accepted: Trash is not available");
        let (revision, state) = service.latest(session)?;
        let q = Trash {
            tag: TrashTag::Trash,
            operation: id.into(),
            session: session.into(),
            children: None,
        };
        let moved = [session.to_owned()];
        self.db.write_with(|tx| {
            order.check(tx, &service, session)?;
            if manage::trashed(tx, session)?.is_some() {
                return Ok(());
            }
            self.may_move(tx, order, &owner, moved.iter())?;
            Self::once_in(
                tx,
                &order.by(),
                ("trash", &q.operation, &q.session),
                &q,
                |tx| service.trash_in(tx, &owner, &q, revision, &state),
            )
        })?;
        self.changed("");
        self.wake_dispatch();
        let _ = service.trash_dead(&owner, &q);
        Ok(())
    }
}
