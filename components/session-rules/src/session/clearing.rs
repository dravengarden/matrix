//! The hold of a Clear. Whoever empties the transcript says when it is over.

use super::super::{Rules as _, clear};
use super::{Command, Refusal, Turn};

impl Turn<'_> {
    pub(super) fn clears(&mut self, command: Command) -> Result<(), Refusal> {
        match command {
            Command::Clear { operation } => {
                self.refuse_trashed()?;
                let state = clear::State {
                    clearing: self.s.clear.is_some(),
                    begun: 0,
                };
                let standing = clear::Standing {
                    unavailable: self.s.moving,
                    captures: usize::from(self.s.fork_staging),
                };
                let begin = clear::Command::Begin { standing };
                clear::Clear::decide(&state, begin, self.now).map_err(Refusal::Clear)?;
                self.s.clear = Some(operation);
            }
            Command::ClearOver { operation } if self.s.clear.as_ref() == Some(&operation) => {
                self.s.clear = None;
                self.drain_automatic();
            }
            _ => {}
        }
        Ok(())
    }
}
