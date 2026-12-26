//! Positive proof for a single stay in Trash. A lost write (including a crash
//! after Trash committed) leaves the entry without permission to expire.
//! Older readers ignore this private setting and see ordinary Trash rows.
use crate::core::{
    Hub,
    settings_keys::{PERSON_TRASH_PREFIX, PERSON_TRASH_SESSION_PREFIX},
};

pub(in crate::server) struct Entry(String);

pub(in crate::server) fn session(id: &str) -> Entry {
    Entry(format!("{PERSON_TRASH_SESSION_PREFIX}{id}"))
}

pub(in crate::server) fn folder(id: &str) -> Entry {
    Entry(format!("{PERSON_TRASH_PREFIX}folder:{id}"))
}

pub(in crate::server) fn draft(owner: &str, id: &str) -> Entry {
    Entry(format!(
        "{PERSON_TRASH_PREFIX}draft:{}:{owner}:{id}",
        owner.len()
    ))
}

impl Entry {
    pub(in crate::server) fn record(self, hub: &Hub, at: i64, person: bool) {
        if person || hub.setting(&self.0).is_some() {
            hub.set_setting(self.0, serde_json::json!(person.then_some(at)));
        }
    }

    pub(in crate::server) fn deliberate(&self, hub: &Hub, at: i64) -> bool {
        hub.setting(&self.0).and_then(|value| value.as_i64()) == Some(at)
    }
}
