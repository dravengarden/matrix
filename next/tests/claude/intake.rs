// Isolated library test. No link is installed and no attempt is dispatched.
#[cfg(test)]
mod intake {
    use super::{GUEST, Joined, ProviderKind};
    use crate::http::{Backend, Caller};
    use actor_contract::EffectClass;
    use anyhow::Result;
    use ledger::Journal;
    use pack_host::{Catalog, Directory, Limits, Runtime, Sample};
    use serde_json::json;
    use std::{fs, path::Path, sync::Arc};

    // CATALOG

    #[tokio::test]
    async fn guest_agent() -> Result<()> {
        super::offline::isolated();
        let id = "claude-code";
        let catalog = catalog_for(id).await?;
        let digest = catalog.pin(id)?.digest().to_owned();
        let root = tempfile::tempdir()?;
        let db = Journal::create(&root.path().join("db"), &root.path().join("stamp"))?;
        Joined::install_events(&db)?;
        let joined = Joined::new(db, catalog, "fixture".into())
            .with_clock(|| 0)
            .with_provider_kinds([(digest, ProviderKind::Claude)])
            .with_admission(|_| crate::join::StartGate::Open);
        GUEST.with(|flag| flag.set(true));
        let create = |session| {
            serde_json::from_value(json!({
                "tag":"create", "provider":id, "operation":"one", "session":session, "first":"first"
            }))
        };
        let person = Caller::Person {
            subject: "fixture".into(),
        };
        let agent = Caller::AgentSession {
            session: "n-source".into(),
        };
        assert!(
            joined.execute(person, create("n-source")?).await.is_ok(),
            "person control failed"
        );
        let answer = joined.execute(agent, create("n-child")?).await;
        GUEST.with(|flag| flag.set(false));
        assert!(answer.is_err(), "agent create accepted");
        assert!(joined.find_registration("n-child")?.is_none());
        assert!(joined.reserve("n-child")?.is_none());
        Ok(())
    }
}
