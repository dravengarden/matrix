//! Project account-bound terminal evidence without inventing a launch.
use super::{Ordering, Shared, Status};

pub(super) async fn retire_custody_session(
    shared: &Shared,
    sid: &str,
    agent_no: u32,
    provider: &str,
    account: &crate::provider_account::ProviderAccountId,
) {
    if account.is_default()
        || !crate::provider_account::MACHINE_PINNED_CUSTODY_PROVIDERS.contains(&provider)
    {
        return;
    }
    let gate = shared.hub.agent_advance_gate(sid);
    let _agent = gate.lock().await;
    let Some((machine, _)) = shared.native_store.lock().clone() else {
        return;
    };
    if !shared
        .hub
        .session_info(sid)
        .is_some_and(|info| custody_matches(&info.meta, &machine, agent_no, provider, account))
        || shared
            .hub
            .ensure_resident(sid, "custody_removal")
            .await
            .is_err()
    {
        return;
    }
    let fenced = shared.projection_fence.lock();
    if *fenced
        || shared.shutdown.load(Ordering::Acquire)
        || !shared.hub.accepts_runtime_projection(sid)
        || !shared.hub.matches_runtime_agent(sid, Some(agent_no))
        || !shared
            .hub
            .session_info(sid)
            .is_some_and(|info| custody_matches(&info.meta, &machine, agent_no, provider, account))
    {
        return;
    }
    super::snapshot::project_status(
        shared,
        sid,
        Status::Exited,
        Some(crate::provider_account::PROVIDER_CUSTODY_REMOVED.into()),
    );
}

fn custody_matches(
    meta: &crate::model::SessionMeta,
    machine: &str,
    agent_no: u32,
    provider: &str,
    account: &crate::provider_account::ProviderAccountId,
) -> bool {
    meta.owner_user_id.is_some()
        && meta.machine_id == machine
        && meta.active_agent_no == agent_no
        && meta.provider == provider
        && &meta.provider_account_id == account
}

// Ordinary exits are hidden in the transcript. Alert once per destructive exit.
pub(super) fn notify_retired_session(shared: &Shared, sid: &str) -> bool {
    use crate::provider_account::PROVIDER_CUSTODY_REMOVED;
    if shared.hub.status(sid) == Some(Status::Exited)
        && shared
            .hub
            .history_page(sid, u64::MAX)
            .is_some_and(|(events, _, _)| {
                events.iter().rev().find_map(|event| match &event.event {
                    crate::core::Event::Lifecycle { status, detail } => {
                        Some((*status, detail.as_deref()))
                    }
                    _ => None,
                }) == Some((Status::Exited, Some(PROVIDER_CUSTODY_REMOVED)))
            })
    {
        return false;
    }
    shared.hub.broadcast_error(Some(sid.to_owned()), format!(
        "{PROVIDER_CUSTODY_REMOVED}: This Machine removed the Provider’s credentials and session home. Start a new session after custody is restored."
    ));
    true
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use cowboy_provider_sdk::{ProviderPackage, StandardProviderSource, build_package};

    /// From the description of a Provider.
    pub(in crate::remote_runtime) fn package(description: &str) -> ProviderPackage {
        let source: StandardProviderSource = serde_json::from_str(description).unwrap();
        build_package(source.compile().unwrap()).unwrap()
    }

    #[tokio::test]
    async fn custody_notice_only_ends_the_matching_machine_account_and_agent() {
        use crate::provider_account::ProviderAccountId;
        let account: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
        let other: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
        let hub = crate::core::Hub::new();
        let sid = "sess-hibernated";
        let provider = "matrix-pi-anthropic";
        let mut meta = crate::store::fixtures::session(sid);
        meta.machine_id = "ovh".into();
        meta.provider_account_id = account.clone();
        meta.provider = provider.into();
        let package = package(include_str!(
            "../../plugins/matrix-pi-anthropic/provider.json"
        ));
        meta.provider_behavior = Some(package.manifest.runtime.behavior);
        meta.provider_version = "fixture".into();
        meta.provider_generation_digest = format!("sha256:{}", "1".repeat(64));
        meta.provider_auth_generation = Some(1);
        meta.status = Status::Exited;
        meta.owner_user_id = Some("owner".into());
        meta.require_runtime_launch().unwrap();
        hub.restore_reconciling_runtime(vec![crate::core::RestoredSession {
            meta,
            log: vec![],
            event_count: 0,
            reached_start: true,
            next_seq: 0,
            queue: vec![],
            drafts: vec![],
            config_options: None,
            config_preferences: serde_json::json!({}),
            mobile_review_state: serde_json::Value::Null,
            folder_id: None,
            last_event_at_ms: None,
        }]);
        let root = tempfile::tempdir().unwrap();
        let store = crate::store::Store::connect("sqlite::memory:", root.path().join("artifacts"))
            .await
            .unwrap();
        let runtime = super::super::RemoteRuntime::for_test(hub.clone(), Vec::new());
        let mut messages = hub.subscribe();
        for (machine, agent, id) in [
            ("other", 1, &account),
            ("ovh", 2, &account),
            ("ovh", 1, &other),
            ("ovh", 1, &account),
            ("ovh", 1, &account),
        ] {
            runtime.attach_native_admission(machine.into(), store.clone());
            super::super::handle_frame(
                &runtime.shared,
                crate::runtime_wire::Frame::ProviderCustodyRemoved {
                    session_id: sid.into(),
                    agent_no: agent,
                    provider: provider.into(),
                    account: id.clone(),
                },
                &mut tokio::io::sink(),
            )
            .await
            .unwrap();
            let valid = machine == "ovh" && agent == 1 && id == &account;
            let (events, _, _) = hub.history_page(sid, u64::MAX).unwrap();
            let retired = events.iter().any(|e| {
                matches!(
                    &e.event,
                    crate::core::Event::Lifecycle { status: Status::Exited, detail: Some(detail) }
                        if detail == "provider_custody_removed"
                )
            });
            assert_eq!(retired, valid);
        }
        let mut alerts = 0;
        while let Ok(frame) = messages.try_recv() {
            if matches!(frame.outbound(),crate::core::Outbound::Error {session_id:Some(id),..} if id==sid)
            {
                alerts += 1;
            }
        }
        assert_eq!(alerts, 1);
    }
}
