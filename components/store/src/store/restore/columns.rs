//! The JSON columns of a session row. What one session has stored must not stop
//! the start of the others, and what cannot be read is not replaced.
use crate::store::QueuedMessage;

/// Without these the session is not restored: it would lose messages, or run
/// with another environment or other settings than its own.
const HOLDING: [&str; 4] = ["queue", "drafts", "execution_binding", "config_preferences"];

/// Whether a session with this unreadable column is not restored.
#[must_use]
pub fn holds_session(column: &str) -> bool {
    HOLDING.contains(&column)
}

/// Reads the columns of one row, and remembers those that it could not read.
#[derive(Default)]
pub(in crate::store) struct Columns {
    unreadable: Vec<&'static str>,
}

impl Columns {
    /// The value in this text, `None` for a text that is no JSON.
    pub(in crate::store) fn json(
        &mut self,
        column: &'static str,
        text: Option<Vec<u8>>,
    ) -> Option<serde_json::Value> {
        let value = serde_json::from_slice(&text?).ok();
        if value.is_none() {
            self.unreadable.push(column);
        }
        value
    }

    /// The messages in this value. Everything else is unreadable, also `null`:
    /// no messages are stored as an empty list.
    pub(in crate::store) fn messages(
        &mut self,
        column: &'static str,
        value: Option<serde_json::Value>,
    ) -> Vec<QueuedMessage> {
        let Some(value) = value else {
            return Vec::new();
        };
        serde_json::from_value(value).unwrap_or_else(|_| {
            self.unreadable.push(column);
            Vec::new()
        })
    }

    /// The settings in this value. No settings are stored as an empty object.
    pub(in crate::store) fn object(
        &mut self,
        column: &'static str,
        value: Option<serde_json::Value>,
    ) -> serde_json::Value {
        let empty = || serde_json::json!({});
        let Some(value) = value else {
            return empty();
        };
        if value.is_object() {
            return value;
        }
        self.unreadable.push(column);
        empty()
    }

    pub(in crate::store) fn usage(
        &mut self,
        value: Option<serde_json::Value>,
    ) -> Option<crate::agent_model::SessionUsage> {
        let usage = serde_json::from_value(value.filter(|value| !value.is_null())?).ok();
        if usage.is_none() {
            self.unreadable.push("last_usage");
        }
        usage
    }

    pub(in crate::store) fn unreadable(self) -> Vec<&'static str> {
        self.unreadable
    }
}
