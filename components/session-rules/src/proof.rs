//! What an observation proves about one attempt to deliver a prompt.
//!
//! An attempt is written at most once. A new one needs proof that the current one
//! was not used, and everything else leaves it uncertain: silence, a deadline, a lost
//! answer, another worker's word. The caller says who spoke and of what, and nothing
//! here reads a provider's text, a clock or a retry policy.

/// Which attempt an observation is about, by the exact command it was written under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum About {
    /// The current one.
    Current,
    /// An earlier or a later one, or one of another session, worker or agent.
    Another,
    /// It does not say, or says it in a way that others share.
    Unknown,
}

/// Who says it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// This Controller, which gave up before the write began.
    BeforeWrite,
    /// The Machine, which knows whether it handed the command to a worker.
    Machine,
    /// The very worker that the one write was bound to.
    ItsWorker,
    /// Another worker, for example the one that replaced it.
    OtherWorker,
    /// Nobody can tell who spoke.
    Unattributed,
}

/// What it says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Said {
    /// In so many words: the prompt was not used and will not be.
    NotUsed,
    /// It was refused, without a word about what became of it before.
    Refused,
    /// It was taken, begun or shown.
    Used,
    /// Nothing came: a deadline, a lost answer or a closed connection.
    Nothing,
}

/// What is already known about the attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Known {
    /// A write may have begun.
    pub written: bool,
    /// Something showed that the agent has it.
    pub used: bool,
    /// Its end was committed before, so this can only repeat it.
    pub settled: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Proof {
    /// It never left. It keeps its place and its request, and costs no try.
    NotWritten,
    /// It left and was certainly not used. This costs one try.
    NotUsed,
    /// The attempt stays as it is.
    Nothing,
    /// It is about something else and must not touch this attempt.
    Elsewhere,
}

impl Proof {
    /// Whether another attempt may be considered at all. Holds, pace, limits and what
    /// a person decided are asked after this.
    #[must_use]
    pub const fn permits_another(self) -> bool {
        matches!(self, Self::NotWritten | Self::NotUsed)
    }

    #[must_use]
    pub const fn costs_a_try(self) -> bool {
        matches!(self, Self::NotUsed)
    }
}

#[must_use]
pub const fn prove(about: About, source: Source, said: Said, known: Known) -> Proof {
    if !matches!(about, About::Current) {
        return Proof::Elsewhere;
    }
    // Contradicting words prove nothing: the agent may have it.
    if known.settled || known.used {
        return Proof::Nothing;
    }
    match (source, said) {
        (Source::BeforeWrite, Said::NotUsed | Said::Refused) if !known.written => Proof::NotWritten,
        (Source::Machine, Said::NotUsed) | (Source::ItsWorker, Said::NotUsed | Said::Refused)
            if known.written =>
        {
            Proof::NotUsed
        }
        _ => Proof::Nothing,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ABOUT: [About; 3] = [About::Current, About::Another, About::Unknown];
    const SOURCES: [Source; 5] = [
        Source::BeforeWrite,
        Source::Machine,
        Source::ItsWorker,
        Source::OtherWorker,
        Source::Unattributed,
    ];
    const SAID: [Said; 4] = [Said::NotUsed, Said::Refused, Said::Used, Said::Nothing];
    const WRITTEN: Known = Known {
        written: true,
        used: false,
        settled: false,
    };

    fn every(mut check: impl FnMut(About, Source, Said, Known)) {
        for about in ABOUT {
            for source in SOURCES {
                for said in SAID {
                    for bits in 0..8 {
                        let known = Known {
                            written: bits & 1 != 0,
                            used: bits & 2 != 0,
                            settled: bits & 4 != 0,
                        };
                        check(about, source, said, known);
                    }
                }
            }
        }
    }

    /// The whole list of what permits another attempt, against every combination.
    #[test]
    fn delivery_a0_only_these_observations_permit_another_attempt() {
        let mut found = Vec::new();
        every(|about, source, said, known| {
            let proof = prove(about, source, said, known);
            if proof.permits_another() {
                assert_eq!(
                    (about, known.used, known.settled),
                    (About::Current, false, false)
                );
                assert_eq!(proof.costs_a_try(), known.written);
                found.push((source, said, known.written));
            } else {
                assert!(!proof.costs_a_try());
            }
        });
        assert_eq!(
            found,
            [
                (Source::BeforeWrite, Said::NotUsed, false),
                (Source::BeforeWrite, Said::Refused, false),
                (Source::Machine, Said::NotUsed, true),
                (Source::ItsWorker, Said::NotUsed, true),
                (Source::ItsWorker, Said::Refused, true),
            ]
        );
    }

    #[test]
    fn delivery_a0_words_about_another_attempt_never_touch_this_one() {
        every(|about, source, said, known| {
            let elsewhere = prove(about, source, said, known) == Proof::Elsewhere;
            assert_eq!(elsewhere, about != About::Current);
        });
    }

    #[test]
    fn delivery_a0_an_unclear_refusal_and_a_lost_answer_prove_nothing() {
        let current = |source, said| prove(About::Current, source, said, WRITTEN);
        for (source, said) in [
            (Source::Unattributed, Said::Refused),
            (Source::Unattributed, Said::NotUsed),
            (Source::Machine, Said::Refused),
            (Source::OtherWorker, Said::NotUsed),
            (Source::ItsWorker, Said::Nothing),
            (Source::BeforeWrite, Said::NotUsed),
        ] {
            assert_eq!(current(source, said), Proof::Nothing, "{source:?} {said:?}");
        }
    }
}
