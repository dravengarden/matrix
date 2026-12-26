//! What leaves the queue, and what waits in it.
//!
//! While the storm guard holds the automatic prompts of a session or its account, only
//! prompts of persons leave, and they pass the ones that wait. The same holds for a
//! notice with a lasting refusal at the head: it leaves only for the causes in
//! [`State::stays`], and for a person's prompt it is as if it were not there.

use std::borrow::Cow;

use super::super::queue::Drain;
use super::{Facts, Item, Kind, Origin, State};

impl Item {
    /// Whether a person wrote it and sends it. Whoever is not known is no person.
    #[must_use]
    pub fn is_persons(&self) -> bool {
        let owner = |by: &Option<Origin>| by.as_ref().is_some_and(Origin::is_owner);
        owner(&self.origin) && owner(&self.by)
    }
}

impl State {
    /// The queue as it leaves: while automatic prompts are held, or a refused notice is
    /// first, the first prompt of a person leads. Persons do not pass each other, so if
    /// that one cannot leave, nothing does. The stored order stays as it is.
    #[must_use]
    pub fn leaving(&self, prompts_held: bool) -> Cow<'_, Self> {
        let passes = |at: &usize| *at > 0 && (prompts_held || self.refused_notice());
        let at = self.queue.iter().position(Item::is_persons).filter(passes);
        let Some(at) = at else {
            return Cow::Borrowed(self);
        };
        let mut view = self.clone();
        let item = view.queue.remove(at);
        view.queue.insert(0, item);
        Cow::Owned(view)
    }

    /// Whether the head came back with a lasting refusal.
    fn refused_head(&self) -> bool {
        self.returned_head().is_some_and(|back| !back.passes)
    }

    /// Whether this is a refused notice that has a slow retry. Those to Claude have
    /// none, so there they leave as everything else does.
    pub(super) fn is_refused_notice(&self, item: &Item) -> bool {
        let refused = || self.returned(item).is_some_and(|back| !back.passes);
        item.kind == Kind::Notice
            && item.request.is_none()
            && !self.identity.counts_restarts
            && refused()
    }

    /// The same for the head.
    #[must_use]
    pub fn refused_notice(&self) -> bool {
        (self.queue.first()).is_some_and(|head| self.is_refused_notice(head))
    }

    /// Whether the head stays because of its refusal. This is the only place that says
    /// it, and it is asked when the head is about to leave. A refused notice goes for
    /// its slow retry, for the return of its worker or Machine, and for a `person` who
    /// asks for it; everything else that was refused goes as before, but not for a
    /// retry of what it waited for.
    #[must_use]
    pub fn stays(&self, by: Drain, person: bool) -> bool {
        match by {
            Drain::SlowRetry | Drain::WorkerBack => false,
            Drain::Automatic => self.refused_notice(),
            Drain::Requested | Drain::RepeatedRequest => !person && self.refused_notice(),
            Drain::Retry => self.refused_head(),
        }
    }
}

impl Facts {
    /// Whether this item has to wait, if `by` sends it.
    pub(super) fn holds(&self, item: &Item, by: Option<&Origin>) -> bool {
        let owner = |by: Option<&Origin>| by.is_some_and(Origin::is_owner);
        self.prompts_held && !(owner(item.origin.as_ref()) && owner(by))
    }
}
