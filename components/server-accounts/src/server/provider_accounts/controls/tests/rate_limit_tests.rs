//! Rate limits scoped to a model quota group: Antigravity meters Gemini and
//! third-party (Claude and GPT) models separately, so one group's refusal
//! parks only that group's sessions, until the group's quota resets.
use super::*;

const CLAUDE: &str = "claude-opus-5-5";
const GEMINI: &str = "gemini-4-neon";

fn rate_limited() -> String {
    proxy_error(
        "antigravity_backend_refusal:rate_limited",
        &json!({"antigravity_backend": {"class": "rate_limited"}}),
    )
}

/// A usage observation whose Claude and GPT five-hour window is used up
/// until `reset_ms` while Gemini has quota left.
fn claude_exhausted(reset_ms: i64) -> Value {
    json!({"rateLimitsByLimitId": {
        "0001-gemini-models": {"limitName": "Gemini Models",
            "primary": {"usedPercent": 0, "resetsAt": reset_ms / 1000 + 600, "windowDurationMins": 300}},
        "0100-claude-and-gpt-models": {"limitName": "Claude and GPT models",
            "primary": {"usedPercent": 50, "resetsAt": reset_ms / 1000 + 86_400, "windowDurationMins": 10080}},
        "0101-claude-and-gpt-models": {"limitName": "Claude and GPT models",
            "primary": {"usedPercent": 100, "resetsAt": reset_ms / 1000, "windowDurationMins": 300}},
    }})
}

#[tokio::test]
async fn a_claude_refusal_parks_only_claude_sessions_until_its_quota_resets() {
    let (fake, controls, _root) = fixture().await;
    fake.models.lock().insert("s1".into(), CLAUDE.into());
    fake.models.lock().insert("s2".into(), GEMINI.into());
    let reset = (now_ms() / 1000 + 4 * 3600) * 1000;
    *fake.rate_limits.lock() = Some(claude_exhausted(reset));
    end(&controls, &fake, "s1", &rate_limited()).await;
    let limited = control(&controls).await;
    assert_eq!(limited.state, AccountState::RateLimited);
    assert_eq!(limited.reason, "rate_limited:claude_gpt");
    assert_eq!(limited.until_ms, Some(reset));
    parked(controls.before_dispatch("s1").await, "Claude and GPT quota");
    assert!(controls.handoff_reason(&meta(&fake, "s1")).is_some());
    // The Claude session may still revive to apply a switch to Gemini.
    assert!(controls.revival_gate(&meta(&fake, "s1")).is_ok());
    // The Gemini session keeps running and leaves the limit in place.
    controls.before_dispatch("s2").await.unwrap();
    assert!(controls.parked_reason(&meta(&fake, "s2")).is_none());
    assert!(controls.revival_gate(&meta(&fake, "s2")).is_ok());
    assert_eq!(control(&controls).await.state, AccountState::RateLimited);
    // Hydrogen uses the same still-available Gemini quota.
    fake.models
        .lock()
        .insert("s2".into(), "gemini-4-hydrogen".into());
    controls.before_dispatch("s2").await.unwrap();
    // GPT draws on the exhausted Claude/GPT quota, not Gemini's.
    fake.models
        .lock()
        .insert("s2".into(), "gpt-oss-120b".into());
    parked(controls.before_dispatch("s2").await, "Claude and GPT quota");
    // A session that switches to Claude parks too.
    fake.models.lock().insert("s2".into(), CLAUDE.into());
    parked(controls.before_dispatch("s2").await, "until");
}

#[tokio::test]
async fn without_a_usage_reset_a_scoped_limit_holds_the_default_hour() {
    let (fake, controls, _root) = fixture().await;
    fake.models.lock().insert("s1".into(), GEMINI.into());
    let before = now_ms();
    end(&controls, &fake, "s1", &rate_limited()).await;
    let limited = control(&controls).await;
    assert_eq!(limited.reason, "rate_limited:gemini");
    let until = limited.until_ms.unwrap();
    assert!(
        until >= before + policy::DEFAULT_RATE_LIMIT_MS
            && until <= now_ms() + policy::DEFAULT_RATE_LIMIT_MS
    );
}

#[tokio::test]
async fn an_unknown_model_parks_every_session_of_the_account() {
    let (fake, controls, _root) = fixture().await;
    fake.models.lock().insert("s2".into(), GEMINI.into());
    end(&controls, &fake, "s1", &rate_limited()).await;
    assert_eq!(control(&controls).await.reason, "rate_limited");
    parked(controls.before_dispatch("s2").await, "until");
    // A scoped limit parks a session whose model is unknown as well.
    let (fake, controls, _root) = fixture().await;
    fake.models.lock().insert("s1".into(), CLAUDE.into());
    end(&controls, &fake, "s1", &rate_limited()).await;
    parked(controls.before_dispatch("s2").await, "until");
}

#[tokio::test]
async fn a_second_groups_refusal_widens_the_limit_to_the_account() {
    let (fake, controls, _root) = fixture().await;
    fake.models.lock().insert("s1".into(), CLAUDE.into());
    fake.models.lock().insert("s2".into(), GEMINI.into());
    let reset = (now_ms() / 1000 + 4 * 3600) * 1000;
    *fake.rate_limits.lock() = Some(claude_exhausted(reset));
    end(&controls, &fake, "s1", &rate_limited()).await;
    // The same group again keeps the scope.
    end(&controls, &fake, "s1", &rate_limited()).await;
    assert_eq!(control(&controls).await.reason, "rate_limited:claude_gpt");
    end(&controls, &fake, "s2", &rate_limited()).await;
    let widened = control(&controls).await;
    assert_eq!(widened.reason, "rate_limited");
    assert_eq!(widened.until_ms, Some(reset));
    parked(controls.before_dispatch("s2").await, "until");
}

#[tokio::test]
async fn an_ended_limit_whose_quota_is_still_used_up_is_extended_not_cleared() {
    let (fake, controls, _root) = fixture().await;
    fake.models.lock().insert("s1".into(), CLAUDE.into());
    fake.models.lock().insert("s2".into(), GEMINI.into());
    let current = control(&controls).await;
    controls
        .enter(
            &current,
            AccountState::RateLimited,
            "rate_limited:claude_gpt",
            Some(now_ms() - 1),
            None,
            false,
        )
        .await
        .unwrap();
    let reset = (now_ms() / 1000 + 3600) * 1000;
    *fake.rate_limits.lock() = Some(claude_exhausted(reset));
    // The Gemini dispatch proceeds; the Claude limit runs on to its reset.
    controls.before_dispatch("s2").await.unwrap();
    let extended = control(&controls).await;
    assert_eq!(extended.state, AccountState::RateLimited);
    assert_eq!(extended.reason, "rate_limited:claude_gpt");
    assert_eq!(extended.until_ms, Some(reset));
    parked(controls.before_dispatch("s1").await, "until");
    // Once usage shows the quota back, the next dispatch resumes the account.
    let current = control(&controls).await;
    controls
        .enter(
            &current,
            AccountState::RateLimited,
            "rate_limited:claude_gpt",
            Some(now_ms() - 1),
            None,
            false,
        )
        .await
        .unwrap();
    *fake.rate_limits.lock() = Some(claude_exhausted(now_ms() - 60_000));
    controls.before_dispatch("s1").await.unwrap();
    let resumed = control(&controls).await;
    assert_eq!(resumed.state, AccountState::Ok);
    assert_eq!(resumed.reason, "rate_limit_ended");
}

#[tokio::test]
async fn a_selection_the_worker_has_not_confirmed_is_no_group() {
    let (fake, controls, _root) = fixture().await;
    fake.models.lock().insert("s1".into(), CLAUDE.into());
    end(&controls, &fake, "s1", &rate_limited()).await;
    // The owner selected Gemini, but the worker still reports Claude.
    fake.models.lock().insert("s2".into(), GEMINI.into());
    let worker = serde_json::from_value(json!({
        "session_id": "s2", "worker_epoch": "epoch-1", "generation": "g", "state": "running",
        "config_options": [{"id": "model", "currentValue": CLAUDE}],
    }))
    .unwrap();
    fake.workers.lock().insert("s2".into(), worker);
    parked(controls.before_dispatch("s2").await, "until");
    // Once the worker reports Gemini, the session proceeds.
    let worker = serde_json::from_value(json!({
        "session_id": "s2", "worker_epoch": "epoch-1", "generation": "g", "state": "running",
        "config_options": [{"id": "model", "currentValue": GEMINI}],
    }))
    .unwrap();
    fake.workers.lock().insert("s2".into(), worker);
    controls.before_dispatch("s2").await.unwrap();
}

#[tokio::test]
async fn an_ended_account_wide_limit_narrows_to_the_group_still_used_up() {
    let (fake, controls, _root) = fixture().await;
    fake.models.lock().insert("s1".into(), CLAUDE.into());
    fake.models.lock().insert("s2".into(), GEMINI.into());
    let current = control(&controls).await;
    controls
        .enter(
            &current,
            AccountState::RateLimited,
            "rate_limited",
            Some(now_ms() - 1),
            None,
            false,
        )
        .await
        .unwrap();
    let reset = (now_ms() / 1000 + 3600) * 1000;
    *fake.rate_limits.lock() = Some(claude_exhausted(reset));
    controls.before_dispatch("s2").await.unwrap();
    let narrowed = control(&controls).await;
    assert_eq!(narrowed.state, AccountState::RateLimited);
    assert_eq!(narrowed.reason, "rate_limited:claude_gpt");
    assert_eq!(narrowed.until_ms, Some(reset));
    parked(controls.before_dispatch("s1").await, "until");
}

#[tokio::test]
async fn the_final_handoff_requeues_on_a_limit_that_ended_after_the_gate() {
    let (fake, controls, _root) = fixture().await;
    fake.models.lock().insert("s1".into(), CLAUDE.into());
    let current = control(&controls).await;
    controls
        .enter(
            &current,
            AccountState::RateLimited,
            "rate_limited:claude_gpt",
            Some(now_ms() - 1),
            None,
            false,
        )
        .await
        .unwrap();
    // The maintenance scan still dispatches it, so its gate can reconcile.
    assert!(controls.parked_reason(&meta(&fake, "s1")).is_none());
    assert!(
        controls
            .handoff_reason(&meta(&fake, "s1"))
            .unwrap()
            .contains("ended")
    );
    controls.before_dispatch("s1").await.unwrap();
    assert!(controls.handoff_reason(&meta(&fake, "s1")).is_none());
}

#[tokio::test]
async fn m2_orchestrator_quota_turn_bound_attribution_legacy_and_acceptance_gate() {
    // 1. Orchestrator models classify as None (account-wide hold).
    for model in [
        "gemini-pro-orchestrator-neon",
        "gemini-pro-orchestrator",
        "gemini-pro-orchestrator-argon",
    ] {
        assert!(policy::is_orchestrator_model(model));
        assert_eq!(policy::quota_group(model), None);
    }
    assert!(!policy::release_supports_m2_orchestrator(""));
    assert!(!policy::release_supports_m2_orchestrator("0.2.52"));
    assert!(!policy::release_supports_m2_orchestrator("0.2.53"));
    assert!(!policy::release_supports_m2_orchestrator("invalid"));
    assert!(policy::release_supports_m2_orchestrator("0.2.54"));
    assert!(policy::release_supports_m2_orchestrator("0.3.0"));
    assert!(policy::orchestrator_grant_matches(
        &["ag-1@1.5.20-6722198040346624".into()],
        "ag-1",
        "1.5.20-6722198040346624"
    ));
    assert!(!policy::orchestrator_grant_matches(
        &["ag-1@1.5.20-other".into()],
        "ag-1",
        "1.5.20-6722198040346624"
    ));

    // 2. Turn-bound 429 refusal uses dispatch model even after mid-turn switch.
    let (fake, controls, _root) = fixture().await;
    fake.models.lock().insert("s1".into(), GEMINI.into()); // switched mid-turn
    fake.models.lock().insert("s2".into(), GEMINI.into());
    end_with_model(&controls, &fake, "s1", &rate_limited(), Some(CLAUDE)).await;
    assert_eq!(control(&controls).await.reason, "rate_limited:claude_gpt");
    // Gemini session on >= M2_ORCHESTRATOR_SAFE_RELEASE proceeds.
    controls.before_dispatch("s2").await.unwrap();

    // 3. Legacy release (< M2_ORCHESTRATOR_SAFE_RELEASE) is parked during active
    //    scoped rate-limit hold, but NOT parked on AccountState::Ok (zero-outage).
    {
        let mut sessions = fake.sessions.lock();
        sessions.get_mut("s2").unwrap().0.provider_version = "0.2.52".into();
    }
    parked(controls.before_dispatch("s2").await, "until");
    // Clear rate limit -> legacy non-Orchestrator session runs normally.
    let current = control(&controls).await;
    controls
        .enter(&current, AccountState::Ok, "cleared", None, None, false)
        .await
        .unwrap();
    controls.before_dispatch("s2").await.unwrap();

    // 4. Orchestrator model fails closed without acceptance grant on >= 0.2.54,
    //    and proceeds once explicitly accepted (while still mapping to account-wide 429).
    fake.models
        .lock()
        .insert("s1".into(), "gemini-pro-orchestrator-neon".into());
    parked(controls.before_dispatch("s1").await, "acceptance grant");
    assert!(controls.revival_gate(&meta(&fake, "s1")).is_err());

    fake.orchestrator_accepted.lock().insert(ACCOUNT.into());
    controls.before_dispatch("s1").await.unwrap();
    assert!(controls.revival_gate(&meta(&fake, "s1")).is_ok());

    // Orchestrator 429 widens conservatively to account-wide hold.
    end_with_model(
        &controls,
        &fake,
        "s1",
        &rate_limited(),
        Some("gemini-pro-orchestrator-neon"),
    )
    .await;
    assert_eq!(control(&controls).await.reason, "rate_limited");
}

/// The holds the shadow observes for the account.
fn shadow(controls: &Controls) -> Option<policy::quota_hold::QuotaHolds> {
    controls.cache.quota_shadow.lock().holds(ACCOUNT).cloned()
}

#[tokio::test]
async fn the_quota_shadow_keeps_groups_apart_without_changing_the_widened_limit() {
    let (fake, controls, _root) = fixture().await;
    fake.models.lock().insert("s1".into(), CLAUDE.into());
    fake.models.lock().insert("s2".into(), GEMINI.into());
    let reset = (now_ms() / 1000 + 4 * 3600) * 1000;
    *fake.rate_limits.lock() = Some(claude_exhausted(reset));
    end(&controls, &fake, "s1", &rate_limited()).await;
    end(&controls, &fake, "s2", &rate_limited()).await;
    let holds = shadow(&controls).unwrap();
    assert_eq!(holds.account_wide, None);
    assert_eq!(holds.groups["claude_gpt"], reset);
    // Gemini's own hour ends long before the widened limit does.
    assert!(holds.groups["gemini"] < reset);
    assert_eq!(
        holds.held_until(Some("gemini"), holds.groups["gemini"]),
        None
    );
    let widened = control(&controls).await;
    assert_eq!(widened.reason, "rate_limited");
    assert_eq!(widened.until_ms, Some(reset));
    parked(controls.before_dispatch("s2").await, "until");
    // The owner's clear forgets the holds with the limit.
    controls
        .enter(&widened, AccountState::Ok, "owner_clear", None, None, false)
        .await
        .unwrap();
    controls.before_dispatch("s1").await.unwrap();
    assert!(shadow(&controls).unwrap().is_empty());
}

#[tokio::test]
async fn the_quota_shadow_settles_with_the_dispatch_that_ends_the_limit() {
    let (fake, controls, _root) = fixture().await;
    fake.models.lock().insert("s1".into(), CLAUDE.into());
    let current = control(&controls).await;
    controls
        .enter(
            &current,
            AccountState::RateLimited,
            "rate_limited:claude_gpt",
            Some(now_ms() - 1),
            None,
            false,
        )
        .await
        .unwrap();
    let reset = (now_ms() / 1000 + 3600) * 1000;
    *fake.rate_limits.lock() = Some(claude_exhausted(reset));
    parked(controls.before_dispatch("s1").await, "until");
    assert_eq!(shadow(&controls).unwrap().groups["claude_gpt"], reset);
}

#[tokio::test]
async fn a_quota_shadow_change_carries_the_enforced_end_and_revision() {
    let (fake, controls, _root) = fixture().await;
    let (sender, mut changes) = tokio::sync::mpsc::channel(8);
    controls.cache.quota_changes.set(sender).unwrap();
    // An unknown model names no reset: both sides hold the same default hour.
    end(&controls, &fake, "s1", &rate_limited()).await;
    let limited = control(&controls).await;
    let change = changes.try_recv().unwrap();
    assert_eq!(change.after.account_wide, limited.until_ms);
    assert_eq!(change.revision, limited.revision);
}
