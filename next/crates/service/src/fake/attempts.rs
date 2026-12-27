//! In-memory analogue of native attempts. Only a fresh slot can invoke the fixture.
//! The session holds a reference, never a copy of the outcome.
use super::{Fixture, Id, Problem, problem};
use std::collections::{BTreeMap, btree_map::Entry};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Outcome {
    Unknown,
    Confirmed,
}

#[derive(Default)]
pub(super) struct Attempts(BTreeMap<Id, Outcome>);

impl Attempts {
    fn once(&mut self, id: &str, effect: impl FnOnce() -> Outcome) -> Result<(), Problem> {
        let Entry::Vacant(slot) = self.0.entry(id.into()) else {
            return Err(problem("operation", "attempt already recorded", id));
        };
        let pending = slot.insert(Outcome::Unknown);
        *pending = effect();
        Ok(())
    }

    pub(super) fn outcome(&self, id: &str) -> Outcome {
        self.0.get(id).copied().unwrap_or(Outcome::Unknown)
    }

    pub(super) fn start(&mut self, id: &str, fixture: Fixture) -> Result<(), Problem> {
        self.once(id, || match fixture {
            Fixture::LostStart | Fixture::LostStartFound => Outcome::Unknown,
            _ => Outcome::Confirmed,
        })
    }

    pub(super) fn lookup(&mut self, id: &str, fixture: Fixture) {
        // The fake can supply positive evidence later, scoped to the original ID.
        if let Some(outcome @ Outcome::Unknown) = self.0.get_mut(id)
            && matches!(fixture, Fixture::LostStartFound | Fixture::LostWriteFound)
        {
            *outcome = Outcome::Confirmed;
        }
    }

    pub(super) fn write(&mut self, id: &str, fixture: Fixture) -> Result<(), Problem> {
        self.once(id, || match fixture {
            // A retained draft is not proof that we may offer another copy.
            Fixture::HeldAsDraft | Fixture::LostWrite | Fixture::LostWriteFound => Outcome::Unknown,
            _ => Outcome::Confirmed,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_second_effect_even_before_a_lookup_settles() {
        let mut attempts = Attempts::default();
        attempts.start("start", Fixture::LostStartFound).unwrap();
        assert!(attempts.once("start", || panic!("second start")).is_err());
        attempts.lookup("other", Fixture::LostStartFound);
        assert_eq!(attempts.outcome("start"), Outcome::Unknown);
        attempts.lookup("start", Fixture::LostStartFound);
        assert_eq!(attempts.outcome("start"), Outcome::Confirmed);
        assert!(attempts.once("start", || panic!("second start")).is_err());
        attempts.write("write", Fixture::HeldAsDraft).unwrap();
        assert!(attempts.once("write", || panic!("second write")).is_err());
        assert_eq!(attempts.outcome("write"), Outcome::Unknown);
    }
}
