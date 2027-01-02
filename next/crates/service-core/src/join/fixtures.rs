//! Checks of this crate that the tests of the host run on their own service.
use super::*;

impl Joined {
    pub fn check_sidebar_disconnect(&self, journal: impl machine_link::Ledger) {
        self.runtime
            .lock()
            .unwrap()
            .background
            .insert("n-test".into(), ("epoch".into(), 2));
        let mut notices = self.notices.subscribe();
        journal.line_closed().unwrap();
        assert!(self.runtime.lock().unwrap().background.is_empty());
        assert_eq!(notices.try_recv().unwrap().0, "n-test");
        journal.line_closed().unwrap();
        assert!(notices.try_recv().is_err());
    }
}

impl Joined {
    pub fn check_gateway_prompt(self, current: &str, older: &str) -> Result<()> {
        let service = self.with_provider_kinds([
            (current.into(), ProviderKind::DeepSeek),
            (older.into(), ProviderKind::DeepSeek),
            ("subscription".into(), ProviderKind::Claude),
        ]);
        let mut reg = Registration {
            delegation: None,
            scope: None,
            owner: Principal::Person("owner".into()),
            provider: "claude-deepseek".into(),
            digest: current.into(),
            creation: "create".into(),
            idle_restart: false,
        };
        let prompt: Request = serde_json::from_value(
            serde_json::json!({"tag":"prompt","session":"n-paid","operation":"first","text":"hello"}),
        )?;
        for digest in [current, older] {
            reg.digest = digest.into();
            service.check_provider(&reg)?;
            assert!(service.person_only(&reg.provider, Some(digest)));
            assert!(service.permits_session_launch(&reg, &reg.provider));
            assert!(!service.permits_session_launch(&reg, "claude-code"));
            assert!(service.floor_reason(&reg).is_none());
            assert!(!service.only_person(&reg));
            service.check_person_send("n-paid", &reg, &prompt)?;
        }
        for digest in ["subscription", "unknown"] {
            reg.digest = digest.into();
            assert!(service.check_provider(&reg).is_err());
            assert!(!service.permits_session_launch(&reg, &reg.provider));
        }
        Ok(())
    }
}
