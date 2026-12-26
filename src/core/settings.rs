//! One in-memory owner. A batch sees one instant, including explicit nulls.
//! The existing mutation path reconciles permission observations before
//! releasing the guard, even when the caller unwinds.
use std::collections::HashMap;

use parking_lot::{Mutex, MutexGuard};
use serde_json::Value;

use super::Hub;

mod keys;
pub use keys::RetainedKey;

#[cfg(test)]
mod tests;

type Values = HashMap<String, Value>;

#[derive(Default)]
pub(super) struct Settings(Mutex<Values>);

impl Settings {
    // Existing compound operations lock sessions first, then settings.
    // Keep the guard private to core. Never await while holding it.
    pub(super) fn lock(&self) -> MutexGuard<'_, Values> {
        self.0.lock()
    }

    pub(super) fn read<const N: usize>(&self, keys: [&str; N]) -> [Option<Value>; N] {
        let values = self.lock();
        keys.map(|key| values.get(key).cloned())
    }

    pub(super) fn snapshot(&self) -> Values {
        self.lock().clone()
    }
}

impl Hub {
    /// Read just the named settings of one session. As with [`Self::settings_at`],
    /// a stored null is distinct from an absent row. The caller supplies the
    /// whole opaque ID, never a suffix extracted by splitting on a colon.
    #[must_use]
    pub fn retained_settings<const N: usize>(
        &self,
        session: &str,
        keys: [RetainedKey; N],
    ) -> [Option<Value>; N] {
        let names = keys.map(|key| format!("{}{session}", key.prefix()));
        self.inner
            .settings
            .read(names.each_ref().map(String::as_str))
    }
}
