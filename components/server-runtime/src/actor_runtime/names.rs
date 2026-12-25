//! Names that belong to Core and its actors written in Rust. They hold whether or
//! not a Home runs those actors: it may start one later.

/// How the names of their actors start.
const ACTORS: &[&str] = &[
    // First: see `session_actors`.
    "session:",
    "approvals:",
    "call:",
    "catalog:",
    "library",
    "notices:",
    "principal:",
    "task:",
    "workflow:",
    #[cfg(test)]
    "tally:",
];

/// How the IDs of their effects start. All effects of a Home share one key, so
/// Packs use other IDs.
const EFFECTS: &[&str] = &[
    "command/",
    "push/",
    "session/",
    // Core's own, for a session that it admits.
    "session-create:",
    #[cfg(test)]
    "tally/",
];

pub(super) fn is_own_effect(id: &str) -> bool {
    EFFECTS.iter().any(|prefix| id.starts_with(prefix))
}

pub(super) fn is_rust_actor(name: &str) -> bool {
    ACTORS.iter().any(|prefix| name.starts_with(prefix))
}

pub(super) fn actors() -> &'static [&'static str] {
    ACTORS
}

pub(super) fn session_actors() -> &'static [&'static str] {
    &ACTORS[..1]
}

pub(super) fn beside_sessions() -> &'static [&'static str] {
    &ACTORS[1..]
}
