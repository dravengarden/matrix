//! What may happen to the widgets of one session, decided from what is stored.
//! The statements in `session_widgets.rs` give the same answers for the main
//! Store; `sequence.rs` compares them.
use super::{OPEN_WIDGETS_PER_SESSION, WIDGETS_PER_SESSION};

/// The session now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Session {
    /// How often it was cleared.
    pub generation: i64,
    /// All widgets it ever had, also the cleared ones.
    pub widgets: i64,
    /// Those that are neither closed nor cleared.
    pub open: i64,
}

/// A widget that is not cleared.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Head {
    pub revision: i64,
    pub state_version: i64,
    pub closed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PublishRefusal {
    /// The write was admitted before a Clear.
    Cleared,
    /// The ID is taken, also by a cleared widget.
    Exists,
    Limit,
}

/// The number of a new widget, which is its handle.
///
/// # Errors
/// When the write is refused.
pub const fn publish(session: Session, admitted: i64, taken: bool) -> Result<i64, PublishRefusal> {
    if session.generation != admitted {
        return Err(PublishRefusal::Cleared);
    }
    if taken {
        return Err(PublishRefusal::Exists);
    }
    if session.widgets >= WIDGETS_PER_SESSION || session.open >= OPEN_WIDGETS_PER_SESSION {
        return Err(PublishRefusal::Limit);
    }
    Ok(session.widgets + 1)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateRefusal {
    Unknown,
    Cleared,
    Closed,
    /// It has this revision.
    Conflict(i64),
}

/// The widget after a new document, or after it was closed with the old one.
///
/// # Errors
/// When the write is refused.
pub const fn update(
    generation: i64,
    admitted: i64,
    widget: Option<Head>,
    expected: i64,
    close: bool,
) -> Result<Head, UpdateRefusal> {
    let cleared = generation != admitted;
    let Some(head) = widget else {
        return Err(if cleared {
            UpdateRefusal::Cleared
        } else {
            UpdateRefusal::Unknown
        });
    };
    if head.closed {
        return Err(UpdateRefusal::Closed);
    }
    if head.revision != expected {
        return Err(UpdateRefusal::Conflict(head.revision));
    }
    if cleared {
        return Err(UpdateRefusal::Cleared);
    }
    Ok(Head {
        revision: head.revision + if close { 0 } else { 1 },
        state_version: head.state_version + 1,
        closed: close,
    })
}

/// Whether a click is recorded. `taken`: its message ID was used before. A
/// closed widget still takes one.
#[must_use]
pub const fn click(generation: i64, admitted: i64, live: bool, taken: bool) -> bool {
    generation == admitted && live && !taken
}

/// A recorded click.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Click {
    /// Of the session when it was recorded. Old records have none.
    pub generation: Option<i64>,
    /// An update made it obsolete.
    pub retired: bool,
    /// Its prompt is in the hands of the queue, or a person took it back.
    pub settled: bool,
}

impl Click {
    /// Whether a start may still have to deliver its prompt.
    #[must_use]
    pub const fn is_open(self, live: bool) -> bool {
        live && !self.retired && !self.settled
    }

    /// Whether its prompt may be queued now, by a write admitted in `admitted`.
    #[must_use]
    pub const fn deliverable(self, generation: i64, admitted: i64, live: bool) -> bool {
        let same = match self.generation {
            Some(own) => own == admitted,
            None => true,
        };
        self.is_open(live) && generation == admitted && same
    }
}
