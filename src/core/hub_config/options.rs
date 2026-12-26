//! Choices shown to a person may include a dormant preview. Neither a
//! preview nor a display filter changes the last report or the selection.
use serde_json::Value;

use crate::matrix_session_rules::configuration::{self, Previews, Release};

#[derive(Clone, Copy)]
pub(super) struct Options<'a> {
    pub reported: Option<&'a Value>,
    pub selected: &'a Value,
    pub previews: &'a Previews,
}

#[derive(Clone, Copy)]
pub(super) enum View {
    Display,
    Report,
}

impl Options<'_> {
    pub fn list(self, view: View, dormant: impl FnOnce() -> Option<Release>) -> Option<Value> {
        match view {
            View::Display => {
                self.previews
                    .displayed(self.reported, self.selected, dormant().as_ref())
            }
            View::Report => self.previews.stored(self.reported, self.selected),
        }
    }

    pub fn current(self, id: &str) -> Option<Value> {
        self.selected
            .get(id)
            .or_else(|| {
                configuration::find(self.reported?, id).and_then(configuration::current_value)
            })
            .cloned()
    }
}
