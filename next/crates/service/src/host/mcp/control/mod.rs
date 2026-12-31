//! control.apply {name, input}: the old catalogue of control operations.
//! Each group of names is one part with its own file.
mod queue;
mod sessions;

use super::{Ask, Door, Family, Reply, answer::no};

pub(super) struct Part {
    /// The names that `control.apply` accepts for this part.
    names: &'static [&'static str],
    /// Gets the whole request; `arguments` is still `{name, input}`.
    answer: fn(Door, Ask) -> Reply,
}

const PARTS: &[Part] = &[queue::PART, sessions::PART];

pub(super) const FAMILY: Family = Family {
    operations: &["control.apply"],
    receipts: None,
    open: |_| PARTS.iter().any(|part| !part.names.is_empty()),
    answer: |door, ask| {
        let name = ask.arguments["name"].as_str().unwrap_or_default();
        match PARTS.iter().find(|part| part.names.contains(&name)) {
            Some(part) => (part.answer)(door, ask),
            None => Box::pin(async { no("unsupported_action") }),
        }
    },
};
