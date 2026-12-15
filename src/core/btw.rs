//! BTW uses Hub fanout directly. No envelope, sequence or persistence.
use super::{Hub, Outbound};
use crate::runtime_wire::BtwEventPayload;

impl Hub {
    pub fn btw_event(
        &self,
        session_id: &str,
        request_id: String,
        conversation_id: String,
        event: BtwEventPayload,
    ) {
        self.fanout(Outbound::BtwEvent {
            session_id: session_id.into(),
            request_id,
            conversation_id,
            event,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{SessionOrigin, Status};
    #[test]
    fn btw_live_fanout_leaves_busy_transcript_and_queue_untouched() {
        let hub = Hub::new();
        hub.create_local_session(
            "s".into(),
            "fixture".into(),
            "/".into(),
            "title".into(),
            SessionOrigin::Web,
            false,
        );
        hub.set_status("s", Status::Busy, None);
        let before = hub.snapshot("s").unwrap().0.len();
        let mut live = hub.subscribe();
        hub.btw_event(
            "s",
            "r".into(),
            "c".into(),
            BtwEventPayload::Completed {
                answer: "private".into(),
                synthetic: false,
            },
        );
        assert!(matches!(
            live.try_recv().unwrap().outbound(),
            Outbound::BtwEvent { .. }
        ));
        assert_eq!(hub.snapshot("s").unwrap().0.len(), before);
        assert_eq!(hub.status("s"), Some(Status::Busy));
        let (queue, drafts) = hub.queue_and_drafts("s", |_| true).unwrap();
        assert!(queue.is_empty() && drafts.is_empty());
        assert!(hub.subscribe().try_recv().is_err());
    }
}
