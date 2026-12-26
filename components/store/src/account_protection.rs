//! Which accounts have which protection: one row for each Provider, its default
//! account and its named accounts apart (chg-n94nxc).
//!
//! The rules themselves stay where they are enforced. They ask here only whether
//! an account is one of theirs, so no property names a Provider. The table is
//! part of a release: nothing at run time changes it, and a change of it is
//! recorded in `tools/claude-boundary-baseline.json` and released alone.
//! Loosening a row needs the owner's word.
use std::collections::BTreeSet;
use std::time::Duration;

use crate::provider_account::ProviderAccountId;

/// Between the starts of two sessions of an account, and of two runs.
pub const START_GAP: Duration = Duration::from_secs(15);

/// The most turns of one account that ran side by side in the 30 days before
/// 26 December 2026. No prompt of a session actor makes them more.
pub const TURNS_SIDE_BY_SIDE: usize = 11;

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

/// How the prompts of its sessions leave, once actors have the sessions.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Prompts {
    /// One at a time, in one queue with those of the Hub, and at most
    /// [`TURNS_SIDE_BY_SIDE`] turns.
    OneQueue,
    SideBySide,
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
    pub prompts: Prompts,
    pub side_questions: SideQuestions,
    pub programs: Programs,
}

impl Protection {
    /// The owner can block it, and its limit stops it.
    #[must_use]
    pub fn has_controls(self) -> bool {
        self.holds < Holds::Nothing
    }

    #[must_use]
    pub fn held_by_refusals(self) -> bool {
        self.holds == Holds::RefusalsBlockAndLimit
    }

    #[must_use]
    pub fn spaces_sessions(self) -> bool {
        self.start_spacing == StartSpacing::SessionsAndRuns
    }

    #[must_use]
    pub fn spaces_runs(self) -> bool {
        self.start_spacing < StartSpacing::None
    }

    /// One automatic start after a failure, and no second one.
    #[must_use]
    pub fn counts_restarts(self) -> bool {
        self.automatic_starts < AutomaticStarts::Free
    }

    #[must_use]
    pub fn waits_in_crash_loop(self) -> bool {
        self.automatic_starts == AutomaticStarts::OnceNeverInCrashLoop
    }

    #[must_use]
    pub fn queues_prompts(self) -> bool {
        self.prompts == Prompts::OneQueue
    }

    #[must_use]
    pub fn counts_side_questions(self) -> bool {
        self.side_questions == SideQuestions::Counted
    }

    #[must_use]
    pub fn programs_only_propose(self) -> bool {
        self.programs == Programs::LookAndPropose
    }
}

const STRICTEST: Protection = Protection {
    holds: Holds::RefusalsBlockAndLimit,
    start_spacing: StartSpacing::SessionsAndRuns,
    automatic_starts: AutomaticStarts::OnceNeverInCrashLoop,
    prompts: Prompts::OneQueue,
    side_questions: SideQuestions::Counted,
    programs: Programs::LookAndPropose,
};

const OPEN: Protection = Protection {
    holds: Holds::Nothing,
    start_spacing: StartSpacing::None,
    automatic_starts: AutomaticStarts::Free,
    prompts: Prompts::SideBySide,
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
    same(
        "matrix-pi-anthropic",
        Protection {
            prompts: Prompts::OneQueue,
            ..WATCHED
        },
    ),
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

/// What the clocks and counters of an account are kept under. The default accounts of
/// all Providers have the same ID and are different accounts; a named one is itself,
/// whichever Provider runs it.
#[must_use]
pub fn clock_key(provider: &str, account: &ProviderAccountId) -> String {
    if account.is_default() {
        format!("{provider} {}", account.as_str())
    } else {
        account.as_str().to_owned()
    }
}

static DIFFERENCES: parking_lot::Mutex<BTreeSet<(&'static str, String)>> =
    parking_lot::Mutex::new(BTreeSet::new());

/// Whether `rule` covers an account of `provider`, while each rule still has its
/// `older` list beside the `table`. Either is enough. A Provider without a row is
/// in no older list, so only one with a row can differ. That is reported once.
#[must_use]
pub fn covers(rule: &'static str, provider: &str, older: bool, table: bool) -> bool {
    if older != table && known(provider) {
        let first = DIFFERENCES.lock().insert((rule, provider.to_owned()));
        if first {
            tracing::error!(
                event_name = signal_codes::SignalCode::AccountProtectionDiffers.as_str(),
                operation = rule,
                provider,
                count = differences(),
                "the table of protected accounts differs from the list of a rule; the stricter counts"
            );
        }
    }
    older || table
}

/// How many rules differed from the table for a Provider, in this process.
#[must_use]
pub fn differences() -> usize {
    DIFFERENCES.lock().len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider_account::{named_only, native_only, supports_account_controls};

    fn loosened(looser: Protection, strict: Protection) -> bool {
        looser.holds > strict.holds
            || looser.start_spacing > strict.start_spacing
            || looser.automatic_starts > strict.automatic_starts
            || looser.prompts > strict.prompts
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
    fn the_stricter_of_both_counts() {
        let before = differences();
        assert!(!covers("a rule", "codex", false, false));
        assert!(covers("a rule", "claude-code", true, true));
        assert!(covers("a rule", "invented", false, true));
        assert_eq!(differences(), before);
        for _ in 0..2 {
            assert!(covers("a loose row", "claude-code", true, false));
            assert!(covers("a loose list", "claude-code", false, true));
            assert_eq!(differences(), before + 2);
        }
    }

    #[test]
    fn default_accounts_have_their_own_clocks_and_named_ones_share() {
        let named = "33333333-3333-4333-8333-333333333333".parse().unwrap();
        let default = ProviderAccountId::default();
        let key = |provider, account| clock_key(provider, account);
        assert_ne!(key("claude-code", &default), key("invented", &default));
        assert_eq!(key("claude-code", &named), key("invented", &named));
    }

    #[test]
    fn a_provider_has_one_row() {
        let names: std::collections::BTreeSet<_> = ROWS.iter().map(|row| row.provider).collect();
        assert_eq!(names.len(), ROWS.len());
    }
}
