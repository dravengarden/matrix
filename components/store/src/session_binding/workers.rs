//! The worker epochs of a session. Epochs have no order, so each one that was seen
//! is stored with what became of it.

use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Epoch {
    Current,
    /// The current one, but the binding changed since it started. It is stored as
    /// current: it is that again if the change is undone.
    Outdated,
    /// Another one came after it.
    Ended,
    /// A Clear discarded its conversation, and none came after it.
    Cleared,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Workers(BTreeMap<String, Epoch>);

/// Whether the launch that a Machine reports is that of the binding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fit {
    Yes,
    No,
    /// No launch was reported.
    Untold,
}

/// What a connected worker is to the session. None of these starts anything.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Seen {
    /// It is the session's worker.
    Current,
    /// It runs on another release, login or directory than the binding has now, as after
    /// a reload whose stop is still to come. It gets no prompt and nothing it says
    /// counts. Whoever changed the binding ends it; no prompt does.
    Outdated,
    /// The worker of a cleared conversation, and none came after it. It gets no
    /// prompt and nothing it says counts. The next prompt that has its admission may
    /// replace it, as one that needs a start.
    Replaceable,
    /// Its launch does not fit the binding, and nobody knows it.
    Unknown,
    /// An epoch that is over is back. A person decides.
    Held,
}

impl Seen {
    #[must_use]
    pub const fn takes_prompts(self) -> bool {
        matches!(self, Self::Current)
    }

    #[must_use]
    pub const fn output_counts(self) -> bool {
        matches!(self, Self::Current)
    }

    /// Whether a prompt with the admission of a start may replace this worker.
    #[must_use]
    pub const fn replaced_by(self, admitted_prompt: bool) -> bool {
        admitted_prompt && matches!(self, Self::Replaceable)
    }
}

impl Epoch {
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Current | Self::Outdated => "current",
            Self::Ended => "ended",
            Self::Cleared => "cleared",
        }
    }

    #[must_use]
    pub fn of(code: &str) -> Option<Self> {
        let all = [Self::Current, Self::Ended, Self::Cleared];
        all.into_iter().find(|epoch| epoch.code() == code)
    }
}

impl FromIterator<(String, Epoch)> for Workers {
    fn from_iter<I: IntoIterator<Item = (String, Epoch)>>(all: I) -> Self {
        Self(all.into_iter().collect())
    }
}

impl Workers {
    pub fn iter(&self) -> impl Iterator<Item = (&str, Epoch)> {
        self.0.iter().map(|(epoch, state)| (epoch.as_str(), *state))
    }

    #[must_use]
    pub fn get(&self, epoch: &str) -> Option<Epoch> {
        self.0.get(epoch).copied()
    }

    #[must_use]
    pub fn current(&self) -> Option<&str> {
        let mut all = self.0.iter();
        all.find_map(|(epoch, state)| (*state == Epoch::Current).then_some(epoch.as_str()))
    }

    /// A Machine reports `epoch` with a connected owner. A new one that fits ends the
    /// one before, a cleared one too. A known one has to fit all the same.
    pub fn connected(&mut self, epoch: &str, fit: Fit) -> Seen {
        match self.get(epoch) {
            Some(Epoch::Current) if fit != Fit::No => Seen::Current,
            Some(Epoch::Current | Epoch::Outdated) => Seen::Outdated,
            Some(Epoch::Cleared) => Seen::Replaceable,
            Some(Epoch::Ended) => Seen::Held,
            None if fit == Fit::Yes => {
                for state in self.0.values_mut() {
                    *state = Epoch::Ended;
                }
                self.0.insert(epoch.to_owned(), Epoch::Current);
                Seen::Current
            }
            None => Seen::Unknown,
        }
    }

    /// A Clear discards the conversation of the current worker.
    pub fn clear(&mut self) {
        for state in self.0.values_mut() {
            if matches!(state, Epoch::Current | Epoch::Outdated) {
                *state = Epoch::Cleared;
            }
        }
    }
}
