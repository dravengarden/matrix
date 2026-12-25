//! While the storm guard holds the automatic prompts of a session or its account,
//! only prompts of persons leave, and they pass the ones that wait.

use std::borrow::Cow;

use super::{Facts, Item, Origin, State};

impl Item {
    /// Whether a person wrote it and sends it. Whoever is not known is no person.
    #[must_use]
    pub fn is_persons(&self) -> bool {
        let owner = |by: &Option<Origin>| by.as_ref().is_some_and(Origin::is_owner);
        owner(&self.origin) && owner(&self.by)
    }
}

impl State {
    /// The queue as it leaves: while automatic prompts are held, the first prompt of a
    /// person leads. Persons do not pass each other, so if that one cannot leave,
    /// nothing does. The stored order stays as it is.
    #[must_use]
    pub fn leaving(&self, prompts_held: bool) -> Cow<'_, Self> {
        let passes = |at: &usize| prompts_held && *at > 0;
        let at = self.queue.iter().position(Item::is_persons).filter(passes);
        let Some(at) = at else {
            return Cow::Borrowed(self);
        };
        let mut view = self.clone();
        let item = view.queue.remove(at);
        view.queue.insert(0, item);
        Cow::Owned(view)
    }
}

impl Facts {
    /// Whether this item has to wait, if `by` sends it.
    pub(super) fn holds(&self, item: &Item, by: Option<&Origin>) -> bool {
        let owner = |by: Option<&Origin>| by.is_some_and(Origin::is_owner);
        self.prompts_held && !(owner(item.origin.as_ref()) && owner(by))
    }
}
