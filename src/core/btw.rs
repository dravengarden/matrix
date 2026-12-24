//! BTW uses Hub fanout directly. No envelope, sequence or persistence.
use super::{Hub, Outbound};
use crate::runtime_wire::BtwEventPayload;

impl Hub {
    pub fn btw_event(
        &self,
        session_id: &str,
        request_id: String,
        conversation_id: String,
        mut event: BtwEventPayload,
    ) {
        if let BtwEventPayload::Error { message, cause } = &mut event {
            // The cause stays here: a client gets only the plain reason.
            let cause = cause.take();
            let provider = self
                .session_info(session_id)
                .map(|info| info.meta.provider)
                .unwrap_or_default();
            tracing::warn!(
                session = %session_id,
                provider = %provider,
                acp_code = cause.as_ref().map(|c| c.code),
                cause = cause.as_ref().map_or("", |c| c.detail.as_str()),
                reason = %message,
                "side question failed"
            );
        }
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
    #[derive(Clone, Default)]
    struct Lines(std::sync::Arc<parking_lot::Mutex<Vec<u8>>>);
    impl std::io::Write for Lines {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn btw_failure_logs_its_cause_and_sends_only_the_reason() {
        let hub = Hub::new();
        hub.create_local_session(
            "s".into(),
            "fixture".into(),
            "/".into(),
            "title".into(),
            SessionOrigin::Web,
            false,
        );
        let mut live = hub.subscribe();
        let lines = Lines::default();
        let writer = lines.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .with_writer(move || writer.clone())
            .finish();
        tracing::subscriber::with_default(subscriber, || {
            hub.btw_event(
                "s",
                "r".into(),
                "c".into(),
                BtwEventPayload::Error {
                    message: "The provider could not answer.".into(),
                    cause: Some(crate::runtime_wire::BtwErrorCause {
                        code: -32603,
                        detail: "bridge closed".into(),
                    }),
                },
            );
        });
        let log = String::from_utf8(lines.0.lock().clone()).unwrap();
        for part in [
            "side question failed",
            "session=s",
            "provider=fixture",
            "acp_code=-32603",
            "bridge closed",
        ] {
            assert!(log.contains(part), "{part} missing in {log}");
        }
        let frame = live.try_recv().unwrap();
        let sent = serde_json::to_string(frame.outbound()).unwrap();
        assert!(sent.contains("The provider could not answer."));
        assert!(!sent.contains("cause") && !sent.contains("bridge closed"));
    }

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
