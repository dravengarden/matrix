use super::Door;
use serde_json::Value;
type Card = (&'static str, fn(&Door) -> String);

/// One topic of the help, declared by the family that answers its operations.
pub struct Topic {
    pub name: &'static str,
    /// Whether anything of the topic works for this session.
    pub open: fn(&Door) -> bool,
    /// The fields of the topic, at least `types`.
    pub value: fn(&Door) -> Value,
    /// Its lines in the topic `actions`.
    pub actions: fn(&Door) -> String,
    /// Exact help for one operation.
    pub cards: &'static [Card],
}
