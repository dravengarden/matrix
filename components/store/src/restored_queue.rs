//! The queue of a session that leaves the Trash. Only what a person sent stays in it.
//! The rest is kept as drafts, so that neither the restore nor a later start of the
//! Controller sends a prompt that nobody asks for any more. The Hub does this with its
//! copy, and the Store once more in the transaction of the restore.
use crate::{
    agent_model::{
        LEGACY_AUTO_CONTINUE_PREFIX, SCHED_PREFIX, WAKEUP_PREFIX, is_tracked_notice_cmid,
    },
    model::QueuedMessage,
};

/// The Controller made this ID itself: nobody pressed send for it.
fn made_here(cmid: &str) -> bool {
    [WAKEUP_PREFIX, SCHED_PREFIX, LEGACY_AUTO_CONTINUE_PREFIX]
        .iter()
        .any(|prefix| cmid.starts_with(prefix))
        || is_tracked_notice_cmid(cmid)
        // A program's retry of such a prompt.
        || (cmid.starts_with("cowboy-retry:") && cmid.split(':').any(|part| part == "automatic"))
}

/// Whether a person sent it, or asked to send it now.
#[must_use]
pub fn sent_by_person(row: &QueuedMessage) -> bool {
    let by = row.initiator.as_ref().or(row.origin.as_ref());
    by.is_some_and(crate::delivery_origin::DeliveryOrigin::is_owner)
        && (row.explicit.is_some() || !row.cmid.as_deref().is_some_and(made_here))
}

/// Move everything else to the drafts, in its order. Returns what was moved, as it was.
pub fn keep_automatic(
    queue: &mut Vec<QueuedMessage>,
    drafts: &mut Vec<QueuedMessage>,
) -> Vec<QueuedMessage> {
    let moved: Vec<_> = queue.extract_if(.., |row| !sent_by_person(row)).collect();
    drafts.extend(moved.iter().cloned().map(|mut row| {
        // The ID of a sender stays: the same prompt is not taken twice.
        row.cmid = row.cmid.filter(|cmid| !made_here(cmid));
        row.initiator = None;
        row.explicit = None;
        row
    }));
    moved
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::delivery_origin::DeliveryOrigin;
    use serde_json::json;

    fn row(id: &str, cmid: &str, by: Option<DeliveryOrigin>) -> QueuedMessage {
        let mut row: QueuedMessage =
            serde_json::from_value(json!({"id": id, "text": id, "cmid": cmid})).unwrap();
        row.origin.clone_from(&by);
        row.initiator = by;
        row
    }

    #[test]
    fn only_what_a_person_sent_stays() {
        let peer = Some(DeliveryOrigin::Peer {
            from_session: "other".into(),
        });
        let controller = Some(DeliveryOrigin::cowboy("schedule"));
        let owner = Some(DeliveryOrigin::Owner);
        let mut asked = row("asked", "asked", peer.clone());
        asked.initiator.clone_from(&owner);
        let mut queue = vec![
            row("wakeup", "__wake__s-1", controller.clone()),
            row("typed", "typed", owner.clone()),
            row("peer", "peer", peer),
            asked,
            row("scheduled", "__sched__d", owner.clone()),
            row("notice", "call-notice:c", controller),
            row("retry", "cowboy-retry:x:automatic", owner),
            row("unknown", "unknown", None),
        ];
        let mut drafts = Vec::new();
        assert_eq!(keep_automatic(&mut queue, &mut drafts).len(), 6);
        let ids =
            |rows: &[QueuedMessage]| rows.iter().map(|row| row.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(&queue), ["typed", "asked"]);
        assert_eq!(
            ids(&drafts),
            ["wakeup", "peer", "scheduled", "notice", "retry", "unknown"]
        );
        let kept: Vec<_> = drafts
            .iter()
            .filter_map(|row| row.cmid.as_deref())
            .collect();
        assert_eq!(kept, ["peer", "unknown"], "the ID of a sender stays");
        assert!(drafts.iter().all(|row| row.initiator.is_none()));
        assert!(keep_automatic(&mut queue, &mut drafts).is_empty());
    }
}
