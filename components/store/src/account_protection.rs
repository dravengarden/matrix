//! Which accounts have which protection: one row for each Provider, its default
//! account and its named accounts apart (chg-n94nxc).
//!
//! The rules themselves stay where they are enforced. They ask here only whether
//! an account is one of theirs, so no property names a Provider. The table is
//! part of a release: nothing at run time changes it, and a change of it is
//! recorded in `tools/claude-boundary-baseline.json` and released alone.
//! Loosening a row needs the owner's word.
use std::time::Duration;

/// Between the starts of two sessions of an account, and of two runs.
pub const START_GAP: Duration = Duration::from_secs(15);

// Each property has its strictest value first, so the stricter of two is the
// smaller one.

/// What stops the use of an account.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Holds {
    /// A refusal by the Provider holds it, too.
    RefusalsBlockAndLimit,
    BlockAndLimit,
    Nothing,
}

/// Whether its sessions start one after another while it recovers, and the runs
/// of its automations always. They are [`START_GAP`] apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum StartSpacing {
    SessionsAndRuns,
    Runs,
    None,
}

/// Whether a session starts again with nobody asking.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum AutomaticStarts {
    /// Once after a failure, and never while the Controller crashes in a loop.
    OnceNeverInCrashLoop,
    OnceAfterFailure,
    Free,
}

/// Questions beside a turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum SideQuestions {
    /// One at a time, spaced and limited.
    Counted,
    Free,
}

/// What programs that watch and repair may do to it by themselves.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Programs {
    LookAndPropose,
    Act,
}

/// The protection of one account.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Protection {
    pub holds: Holds,
    pub start_spacing: StartSpacing,
    pub automatic_starts: AutomaticStarts,
    pub side_questions: SideQuestions,
    pub programs: Programs,
}

const STRICTEST: Protection = Protection {
    holds: Holds::RefusalsBlockAndLimit,
    start_spacing: StartSpacing::SessionsAndRuns,
    automatic_starts: AutomaticStarts::OnceNeverInCrashLoop,
    side_questions: SideQuestions::Counted,
    programs: Programs::LookAndPropose,
};

const OPEN: Protection = Protection {
    holds: Holds::Nothing,
    start_spacing: StartSpacing::None,
    automatic_starts: AutomaticStarts::Free,
    side_questions: SideQuestions::Free,
    programs: Programs::Act,
};

/// An account of a vendor with rules about programs, and with no rule here yet.
const WATCHED: Protection = Protection {
    programs: Programs::LookAndPropose,
    ..OPEN
};

struct Row {
    provider: &'static str,
    default: Protection,
    named: Protection,
}

const fn same(provider: &'static str, protection: Protection) -> Row {
    Row {
        provider,
        default: protection,
        named: protection,
    }
}

const ROWS: &[Row] = &[
    Row {
        provider: "claude-code",
        // It has no record in which a hold could be stored.
        default: Protection {
            holds: Holds::Nothing,
            start_spacing: StartSpacing::Runs,
            automatic_starts: AutomaticStarts::OnceAfterFailure,
            ..STRICTEST
        },
        named: STRICTEST,
    },
    same(
        "antigravity",
        Protection {
            holds: Holds::BlockAndLimit,
            ..WATCHED
        },
    ),
    same("matrix-pi-anthropic", WATCHED),
    same("matrix-pi-gemini", WATCHED),
    same("claude-deepseek", OPEN),
    same("codex", OPEN),
    same("codex-deepseek", OPEN),
    same("deepseek-harness", OPEN),
    same("grok", OPEN),
    same("matrix-pi-deepseek", OPEN),
    same("matrix-pi-openai", OPEN),
];

/// A Provider without a row: a plugin from outside the repository. All default
/// accounts have the same ID, so a stored hold of one would hold those of others.
const NO_ROW: Row = Row {
    provider: "",
    default: Protection {
        holds: Holds::Nothing,
        ..STRICTEST
    },
    named: STRICTEST,
};

fn row(provider: &str) -> Option<&'static Row> {
    ROWS.iter().find(|row| row.provider == provider)
}

/// The protection of the default account of `provider`, or of a named one.
#[must_use]
pub fn of(provider: &str, default: bool) -> Protection {
    let row = row(provider).unwrap_or(&NO_ROW);
    if default { row.default } else { row.named }
}

/// Whether `provider` has a row.
#[must_use]
pub fn known(provider: &str) -> bool {
    row(provider).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider_account::{named_only, native_only, supports_account_controls};

    fn loosened(looser: Protection, strict: Protection) -> bool {
        looser.holds > strict.holds
            || looser.start_spacing > strict.start_spacing
            || looser.automatic_starts > strict.automatic_starts
            || looser.side_questions > strict.side_questions
            || looser.programs > strict.programs
    }

    #[test]
    fn every_row_says_what_the_lists_of_accounts_say() {
        for Row { provider, .. } in ROWS {
            for default in [true, false] {
                let row = of(provider, default);
                let holds = if native_only(provider) && !default {
                    Holds::RefusalsBlockAndLimit
                } else if named_only(provider) || supports_account_controls(provider) && !default {
                    Holds::BlockAndLimit
                } else {
                    Holds::Nothing
                };
                assert_eq!(row.holds, holds, "{provider} {default}");
            }
        }
    }

    #[test]
    fn a_provider_without_a_row_gets_the_strictest_values() {
        for provider in [
            "",
            "invented",
            "claude-code.anthropic",
            "matrix-pi",
            "Codex",
        ] {
            assert!(!known(provider));
            assert_eq!(of(provider, false), STRICTEST);
            let default = of(provider, true);
            assert_eq!(default.holds, Holds::Nothing);
            assert_eq!(
                Protection {
                    holds: STRICTEST.holds,
                    ..default
                },
                STRICTEST
            );
        }
        for Row {
            provider,
            default,
            named,
        } in ROWS
        {
            assert!(!loosened(STRICTEST, *default), "{provider}");
            assert!(!loosened(STRICTEST, *named), "{provider}");
        }
    }

    #[test]
    fn a_provider_has_one_row() {
        let names: std::collections::BTreeSet<_> = ROWS.iter().map(|row| row.provider).collect();
        assert_eq!(names.len(), ROWS.len());
    }
}
