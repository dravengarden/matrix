//! While the storm guard holds the automatic prompts of a session or its account,
//! only prompts of persons leave, and they pass the ones that wait.

use super::{Facts, Item, Origin, State, Turn};

impl Item {
    /// Whether a person wrote it and sends it. Whoever is not known is no person.
    #[must_use]
    pub fn is_persons(&self) -> bool {
        let owner = |by: &Option<Origin>| by.as_ref().is_some_and(Origin::is_owner);
        owner(&self.origin) && owner(&self.by)
    }
}

impl State {
    /// Bring the first prompt of a person to the front, if none is there. True if
    /// one moved.
    pub fn persons_first(&mut self) -> bool {
        let at = self.queue.iter().position(Item::is_persons);
        let Some(at) = at.filter(|at| *at > 0) else {
            return false;
        };
        let item = self.queue.remove(at);
        self.queue.insert(0, item);
        true
    }
}

impl Facts {
    /// Whether this item has to wait, if `by` sends it.
    pub(super) fn holds(&self, item: &Item, by: Option<&Origin>) -> bool {
        let owner = |by: Option<&Origin>| by.is_some_and(Origin::is_owner);
        self.prompts_held && !(owner(item.origin.as_ref()) && owner(by))
    }
}

impl Turn<'_> {
    pub(super) fn let_persons_pass(&mut self) {
        if self.facts.prompts_held && self.s.persons_first() {
            self.settle_requests();
        }
    }
}
