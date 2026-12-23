//! The changes that reach the SQL tables, so that a test can give the same
//! ones to the actor.
use super::{Caller, Command, change::Change, rows::Rows};
use crate::{model::short_id, store::policy_profiles::registry::approved_adoption};
use rand::rngs::StdRng;
use std::cell::RefCell;

/// A change as the tables got it. They may have refused it afterwards.
pub struct Seen {
    pub owner: String,
    pub change: Change,
    /// Whether its adoption had an approval.
    approved: bool,
    random: Option<StdRng>,
}

impl Seen {
    /// The same change for the actor, with the IDs that the tables took. A
    /// change that `rows` refuse becomes a command as well.
    #[must_use]
    pub fn command(self, mut rows: Rows) -> Command {
        let mut caller = Caller::new(&self.owner, Some(self.approved));
        let mut decide = || {
            let _ = rows.decide(&self.owner, &self.change, &mut caller);
        };
        match self.random {
            Some(random) => short_id::again(random, decide),
            None => decide(),
        }
        caller.command(self.change)
    }
}

tokio::task_local! { static SEEN: RefCell<Vec<Seen>>; }

/// Run `work` and return the changes it asked for.
pub async fn observed<T>(work: impl Future<Output = T>) -> (T, Vec<Seen>) {
    SEEN.scope(RefCell::default(), async {
        let done = work.await;
        (done, SEEN.with(RefCell::take))
    })
    .await
}

pub(in crate::store) fn saw(owner: &str, change: impl FnOnce() -> Change) {
    let _ = SEEN.try_with(|seen| {
        let change = change();
        let approved = match &change {
            Change::Agent(write) => match (write.edit, &write.selections) {
                (Some((expected, _)), Some(set)) => {
                    approved_adoption(owner, &write.id, expected, set).is_ok()
                }
                _ => false,
            },
            _ => false,
        };
        seen.borrow_mut().push(Seen {
            owner: owner.to_owned(),
            change,
            approved,
            random: short_id::position(),
        });
    });
}
