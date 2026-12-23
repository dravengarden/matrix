//! The wait of a prompt that came back without having reached a worker. Session
//! maintenance sends it again; nothing else does while its session has none.
use super::settings_keys::SESSION_RESOURCE_WAIT_PREFIX;
use super::{Hub, next_wait};

/// The Machine that runs the session's worker is not connected.
pub const MACHINE_CONNECTION_WAIT: &str = "waiting for Machine connection";

const RETURNED: &str = "retry_dispatch";

impl Hub {
    /// Keep the automatic retry of `cmid`, even across a crashed worker,
    /// without acquiring an explicit send's Pause bypass.
    pub fn wait_for_dispatch(&self, session: &str, reason: &str, cmid: Option<&str>) {
        self.set_resource_wait(session, Some(reason.to_owned()));
        // The Hub serializes every wait write. The wait keeps when it began and
        // an admitted prompt's right to the execution-Machine retry.
        self.edit_resource_wait(session, |current| {
            let mut wait = next_wait(current.as_ref(), reason);
            if let Some(cmid) = cmid {
                wait[RETURNED] = serde_json::json!(cmid);
            }
            Some(wait)
        });
    }

    /// The current row of the prompt the wait names, while it leads the queue.
    /// Requeueing gives a prompt a new row.
    pub fn returned_row_at_head(&self, session: &str) -> Option<String> {
        let wait = self.setting(&format!("{SESSION_RESOURCE_WAIT_PREFIX}{session}"))?;
        let returned = wait.get(RETURNED)?.as_str()?;
        self.inspect_session(session, |s| {
            let head = s.queue.first()?;
            (head.cmid.as_deref() == Some(returned)).then(|| head.id.clone())
        })?
    }
}
