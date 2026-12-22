//! Questions the rules ask of a session's held history.
//!
//! The caller describes each held event as a [`Row`]; the history itself stays
//! where it is. Rows are given oldest first and may lack an unknown older part.

/// One event, as far as a turn's shape depends on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Row<'a> {
    /// A person or a peer prompted. A steered prompt joins the running turn.
    Prompt {
        steered: bool,
    },
    /// The agent answered, in a message it may have named.
    Answer {
        id: Option<&'a str>,
    },
    /// The agent thought or used a tool.
    Work,
    /// The native context was renewed, cutting at `before`.
    Renewed {
        before: Option<u64>,
    },
    /// The native context was cleared or replaced.
    Cleared,
    TurnEnded,
    Other,
}

impl Row<'_> {
    const fn is_boundary(self) -> bool {
        matches!(self, Self::Renewed { .. } | Self::Cleared)
    }

    const fn starts_turn(self) -> bool {
        matches!(self, Self::Prompt { steered: false })
    }
}

/// Where a requested fork point stands in the source's held history.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ForkPoint {
    /// The last assistant message of a turn that has ended.
    Completed,
    /// The message ends a turn that is still running.
    Running,
    /// Another assistant message follows it in the same turn.
    NotTurnFinal,
    /// Older than the held part; the adapter validates it.
    NotLoaded,
    Missing,
}

/// The rows after the last one of the named answer.
fn after_answer<'r, 'a>(rows: &'r [Row<'a>], message_id: &str) -> Option<&'r [Row<'a>]> {
    let index = rows
        .iter()
        .rposition(|row| matches!(row, Row::Answer { id: Some(id) } if *id == message_id))?;
    Some(&rows[index + 1..])
}

/// Locate an answer as a fork point. `complete` says that `rows` reaches back
/// to the session's beginning, `running` that a turn is running.
#[must_use]
pub fn fork_point(rows: &[Row<'_>], message_id: &str, complete: bool, running: bool) -> ForkPoint {
    let Some(following) = after_answer(rows, message_id) else {
        return if complete {
            ForkPoint::Missing
        } else {
            ForkPoint::NotLoaded
        };
    };
    // An answer before a renewal belongs to a native context that is gone.
    if following.iter().any(|row| row.is_boundary()) {
        return ForkPoint::Missing;
    }
    for row in following {
        match row {
            row if row.starts_turn() => return ForkPoint::Completed,
            Row::Answer { id: Some(other) } if *other != message_id => {
                return ForkPoint::NotTurnFinal;
            }
            _ => {}
        }
    }
    if running {
        ForkPoint::Running
    } else {
        ForkPoint::Completed
    }
}

/// Where a history kept through one turn is cut.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cut {
    /// Right after this row, the turn's end.
    After(usize),
    /// Right before this row, the prompt that began the next turn.
    Before(usize),
}

/// The cut that keeps the turn of the named answer, once that turn has ended.
#[must_use]
pub fn turn_cut(rows: &[Row<'_>], message_id: &str) -> Option<Cut> {
    let following = after_answer(rows, message_id)?;
    let start = rows.len() - following.len();
    (start..).zip(following).find_map(|(index, row)| match row {
        Row::TurnEnded => Some(Cut::After(index)),
        row if row.starts_turn() => Some(Cut::Before(index)),
        _ => None,
    })
}

/// The answer that ended the newest finished turn of the current context.
/// While the agent works, its answers so far are not a fork point, so the walk
/// starts behind the running turn's prompt.
#[must_use]
pub fn last_answer<'a>(
    rows: impl DoubleEndedIterator<Item = Row<'a>>,
    running: bool,
) -> Option<&'a str> {
    let mut finished = !running;
    for row in rows.rev() {
        match row {
            row if row.starts_turn() => finished = true,
            Row::Answer { id: Some(id) } if finished => return Some(id),
            row if row.is_boundary() => return None,
            _ => {}
        }
    }
    None
}

/// The named answer of the turn that is just ending; `rows` ends before that
/// turn's end.
#[must_use]
pub fn ending_answer<'a>(rows: impl DoubleEndedIterator<Item = Row<'a>>) -> Option<&'a str> {
    for row in rows.rev() {
        match row {
            Row::Answer { id: Some(id) } if !id.is_empty() => return Some(id),
            Row::TurnEnded | Row::Prompt { .. } | Row::Renewed { .. } | Row::Cleared => {
                return None;
            }
            _ => {}
        }
    }
    None
}

/// Whether the renewal that cut at `before` still awaits its first answer: the
/// newest boundary is that renewal and no agent output follows it.
#[must_use]
pub fn renewal_pending<'a>(
    rows: impl DoubleEndedIterator<Item = Row<'a>>,
    complete: bool,
    before: u64,
) -> bool {
    for row in rows.rev() {
        match row {
            Row::Renewed { before: cut } => return cut == Some(before),
            Row::Answer { .. } | Row::Work | Row::Cleared => return false,
            _ => {}
        }
    }
    // The marker left the held part with no answer after it.
    !complete
}
