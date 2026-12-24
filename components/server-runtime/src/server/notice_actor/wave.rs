//! Results of parallel work arrive as one notice. The tasks of today
//! (`peer_notices/wave.rs`) and the actor both decide with these.
use std::time::Duration;

use sha2::{Digest as _, Sha256};

/// A result that may wait does so for this long at most.
pub const HOLD: Duration = Duration::from_mins(15);
pub const MAX_CHARS: usize = 64_000;

/// Whether a new result, and all that wait with it, leave now. `open` counts
/// the other watches of the session that have no result yet.
#[must_use]
pub const fn leaves_now(may_wait: bool, open: usize) -> bool {
    !may_wait || open == 0
}

/// The message ID of the notice for these members, `(sender, target, prompt)`
/// in the order of target and prompt. One alone keeps the ID of its watch.
#[must_use]
pub fn notice_id(members: &[(&str, &str, &str)]) -> String {
    let prefix = crate::agent_model::PEER_NOTICE_PREFIX;
    if let [(_, target, prompt)] = members {
        return format!("{prefix}{target}:{prompt}");
    }
    // A JSON tuple array is unambiguous even if ids contain separators.
    let hash = Sha256::digest(serde_json::to_vec(members).expect("watch keys serialize"));
    format!("{prefix}wave:{}", &format!("{hash:x}")[..24])
}

/// One text for several results, with a part of each.
#[must_use]
pub fn combined(texts: &[&str]) -> String {
    let mut text = format!("[Matrix] {} watched sessions finished:", texts.len());
    // Keep every member represented, even for a full 256-watch wave.
    let per_notice = MAX_CHARS.saturating_sub(text.chars().count()) / texts.len().max(1);
    for (index, individual) in texts.iter().enumerate() {
        let individual = individual
            .strip_prefix("[Matrix] ")
            .or_else(|| individual.strip_prefix("[Cowboy] "))
            .unwrap_or(individual);
        let prefix = format!("\n\n{}. ", index + 1);
        text.push_str(&prefix);
        let limit = per_notice.saturating_sub(prefix.chars().count());
        if individual.chars().count() <= limit {
            text.push_str(individual);
        } else {
            let lead = limit.saturating_sub(1) / 2;
            let tail = limit.saturating_sub(1 + lead);
            text.extend(individual.chars().take(lead));
            text.push('…');
            text.extend(
                individual
                    .chars()
                    .skip(individual.chars().count().saturating_sub(tail)),
            );
        }
    }
    text
}
