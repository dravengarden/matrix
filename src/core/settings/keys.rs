//! The queue import owns the classification. In particular, a setting that
//! must be settled before import is not a retained setting.
use crate::session_import::{SETTINGS, Setting};

/// A registered prefix whose value stays behind when the queue moves.
/// Construction is closed over the import registry, including private marks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RetainedKey(&'static str);

impl RetainedKey {
    #[must_use]
    pub fn from_prefix(prefix: &str) -> Option<Self> {
        SETTINGS.iter().find_map(|&(name, kind)| {
            (name == prefix && matches!(kind, Setting::Stays)).then_some(Self(name))
        })
    }

    #[must_use]
    pub const fn prefix(self) -> &'static str {
        self.0
    }
}
