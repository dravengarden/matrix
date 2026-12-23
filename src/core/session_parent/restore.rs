//! The relationship marks of all sessions at Controller startup. Each mark
//! alone would project every sidebar row again, for hundreds of marks.
use super::{Hub, sidebar_roots};

/// What the stored settings say about one session. `None` leaves it alone.
pub(in crate::core) struct RestoredMarks {
    session: String,
    pub(in crate::core) continued_from: Option<Option<String>>,
    pub(in crate::core) forked_from: Option<String>,
    /// The owner kept working here after the handoff.
    pub(in crate::core) handoff_resumed: bool,
}

impl RestoredMarks {
    pub(in crate::core) fn new(session: &str) -> Self {
        Self {
            session: session.to_owned(),
            continued_from: None,
            forked_from: None,
            handoff_resumed: false,
        }
    }
}

impl Hub {
    /// Place all `marks`, then project them once. Returns the sessions that
    /// own their work again, in the order of `marks`, for the caller to
    /// resume. A mark whose session is gone is skipped; a deleted session at
    /// the other end of a mark is an ordinary state.
    pub(in crate::core) fn place_restored_marks(&self, marks: Vec<RestoredMarks>) -> Vec<String> {
        let mut sessions = self.sidebar_sessions();
        let before = sidebar_roots(&sessions);
        let mut changed = Vec::new();
        let mut resumed = Vec::new();
        for mark in marks {
            let Some(session) = sessions.get_mut(&mark.session) else {
                continue;
            };
            let meta = &mut session.meta;
            let mut differs = false;
            if let Some(source) = mark.continued_from
                && meta.continued_from != source
            {
                meta.continued_from = source;
                differs = true;
            }
            if mark.forked_from.is_some() && meta.forked_from != mark.forked_from {
                meta.forked_from = mark.forked_from;
                differs = true;
            }
            if mark.handoff_resumed && !meta.handoff_resumed {
                meta.handoff_resumed = true;
                resumed.push(mark.session.clone());
                differs = true;
            }
            if differs {
                changed.push(mark.session);
            }
        }
        if !changed.is_empty() {
            let changed: Vec<&str> = changed.iter().map(String::as_str).collect();
            self.reproject_sidebar_rows(&mut sessions, before, &changed);
        }
        resumed
    }
}

#[cfg(test)]
mod tests;
