//! Names that belong to actors written in Rust. They hold whether or not a Home
//! runs those actors: it may start one later.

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

pub(super) fn actors() -> &'static [&'static str] {
    ACTORS
}

pub(super) fn session_actors() -> &'static [&'static str] {
    &ACTORS[..1]
}

pub(super) fn beside_sessions() -> &'static [&'static str] {
    &ACTORS[1..]
}
