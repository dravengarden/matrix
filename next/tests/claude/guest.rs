// Included only in the disposable library test binary, inside join::provider.
#[cfg(test)]
mod offline {
    use super::Joined;
    use machine_wire::{RuntimeEvent, WorkerState};
    use provider_signals::{Decision, event};

    const ID: &str = "claude-code";

    #[test]
    fn guest_boundary() {
        check_gate(false);
    }

    #[test]
    fn guest_unset_mutant() {
        check_gate(true);
    }

    fn check_gate(broken: bool) {
        assert!(!Joined::permits_launch(ID, ID));
        isolated();
        super::GUEST.with(|flag| flag.set(!broken));
        assert!(Joined::permits_launch(ID, ID));
        assert!(!Joined::permits_launch(ID, "fixture"));
        std::thread::spawn(|| assert!(!Joined::permits_launch(ID, ID)))
            .join()
            .unwrap();
        super::GUEST.with(|flag| flag.set(false));
        assert!(!Joined::permits_launch(ID, ID));
    }

    pub(super) fn isolated() {
        assert!(std::path::Path::new("/run/real-program-guest").is_file());
        let devices = std::fs::read_dir("/sys/class/net").unwrap();
        assert_eq!(devices.count(), 1);
        assert!(std::path::Path::new("/sys/class/net/lo").exists());
    }

    #[test]
    fn guest_signals() {
        let mut missing = Vec::new();
        for (kind, expected) in [
            ("oauth_org_not_allowed", "login_rejected"),
            ("verification_required", "verification_required"),
            ("account_on_hold", "account_on_hold"),
            ("authentication_failed", "authentication_failed"),
            ("invalid_request", "invalid_request"),
            ("rate_limit", "rate_limit"),
            ("new_error", "unknown_refusal"),
        ] {
            let message = format!(r#"Internal error: {{"errorKind":"{kind}"}}"#);
            for (source, frame) in [
                (
                    "error",
                    RuntimeEvent::Error {
                        message: message.clone(),
                    },
                ),
                (
                    "crash",
                    RuntimeEvent::Status {
                        state: WorkerState::Crashed,
                        detail: Some(message.clone()),
                    },
                ),
                (
                    "ending",
                    RuntimeEvent::TurnEnded {
                        turn_id: "turn".into(),
                        stop_reason: format!("error: {message}"),
                        usage: None,
                    },
                ),
            ] {
                if !matches!(event(ID, &frame), Some(Decision::Account { name, .. }) if name == expected)
                {
                    missing.push(format!("{kind}/{source}"));
                }
            }
            let text = RuntimeEvent::Update {
                cmid: None,
                update: serde_json::json!({"text":message}),
            };
            assert_eq!(event(ID, &text), None);
        }
        let refusal = RuntimeEvent::TurnEnded {
            turn_id: "turn".into(),
            stop_reason: "Refusal".into(),
            usage: None,
        };
        if !matches!(event(ID, &refusal), Some(d) if !matches!(d, Decision::Account {..} | Decision::Conversation))
        {
            missing.push("session refusal".into());
        }
        assert!(missing.is_empty(), "missing signals: {missing:?}");
    }
}
