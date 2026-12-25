//! A managed prompt must wait for its actual preset, not optimistic UI state.
use super::*;
#[cfg(test)]
use crate::server::native_configuration::confirmed;
use crate::server::native_configuration::matches;

pub struct Failure {
    pub code: &'static str,
    pub detail: Option<String>,
}

impl From<&'static str> for Failure {
    fn from(code: &'static str) -> Self {
        Self { code, detail: None }
    }
}

/// Whether the worker of `child` may not start yet. The child shows why.
pub(super) fn held(state: &AppState, child: &str) -> bool {
    let reason = provider_accounts::controls::start_held(&state.accounts, child, true);
    if let Some(reason) = reason {
        session_maintenance::wait(&state.hub, child, reason);
    }
    reason.is_some()
}

/// The time by which the launch of `record` is judged. What it waited for does
/// not count: the end of a crash loop, and then its turn to start.
pub(super) fn launch_time(state: &AppState, record: &Record) -> i64 {
    let (now, created) = (now_ms(), record.created_at_ms);
    let held = provider_accounts::controls::waited_until_ms(
        &state.accounts,
        &record.child_session_id,
        now,
    )
    .map_or(0, |end| (end - created).max(0));
    now - held
}

pub(super) async fn check_resume(
    state: &AppState,
    store: &Store,
    record: &Record,
    unstarted: Option<&Request>,
) -> Result<(), Step> {
    match resume_child(state, record).await {
        Ok(()) => Ok(()),
        Err(RETRY) => Err(Step::Wait(POLL)),
        Err(code) => {
            if advance(state, store, record, fail(code, None)).await
                && let Some(request) = unstarted
            {
                release_refused_child(state, record, request);
            }
            Err(Step::Again)
        }
    }
}

pub(super) async fn delivery_cursor(
    state: &Arc<AppState>,
    store: &Store,
    record: &Record,
    request: &Request,
) -> Result<u64, Step> {
    check_resume(state, store, record, Some(request)).await?;
    state
        .hub
        .last_event_seq(&record.child_session_id)
        .ok_or(Step::Wait(Duration::from_secs(1)))
}

pub async fn ready_for_reconfirm(
    state: &AppState,
    store: &Store,
    record: &Record,
    request: &Request,
) -> Result<(), Failure> {
    let expected = super::super::coordinator::readiness::expected_resume_for_reconfirm(
        state, record, request,
    )?;
    ready(state, store, record, expected.as_deref()).await
}

pub async fn ready(
    state: &AppState,
    store: &Store,
    record: &Record,
    expected_resume: Option<&str>,
) -> Result<(), Failure> {
    let child = &record.child_session_id;
    // Without a preset the child would run its default model, which the
    // reviewer allowlist never vetted.
    if record.purpose.is_review() && record.preset.is_none() {
        return Err("review_model_not_allowed".into());
    }
    // Presets resolve against the claimed generation; the worker launches the
    // child's pinned one. They must be the same release.
    let child_meta = state.hub.session_info(child).ok_or("child_removed")?.meta;
    if record.provider_version.as_deref() != Some(child_meta.provider_version.as_str())
        || record.provider_generation_digest.as_deref()
            != Some(child_meta.provider_generation_digest.as_str())
    {
        return Err("generation_changed".into());
    }
    // Reapply the immutable call intent on recovery too: option reconciliation
    // may have retired an unsupported value since the original registration.
    let applied = if record.preset.is_some() {
        apply_preset(
            state,
            record,
            record
                .provider_version
                .as_deref()
                .ok_or("preset_unavailable")?,
            record
                .provider_generation_digest
                .as_deref()
                .ok_or("preset_unavailable")?,
        )?
    } else {
        None
    };
    // Capture before native startup: later option reconciliation may retire an
    // unsupported preference. That must not turn an explicit choice into a
    // successful default-model call. A review confirms exactly the values
    // that passed the reviewer check, not whatever preferences hold later.
    let expected = match applied {
        Some(values) if record.purpose.is_review() => values,
        _ => state
            .hub
            .config_preferences(child)
            .ok_or("configuration_unavailable")?,
    };
    if held(state, child) {
        return Err(RETRY.into());
    }
    resume_child(state, record).await?;
    state
        .supervisor
        .start_registered_session_requiring_resume(child, expected_resume)
        .map_err(|error| match error.as_str() {
            "conversation_unavailable" => "conversation_unavailable",
            "account_busy" => "account_busy",
            "account_purge_in_progress" => "account_purge_in_progress",
            "broker_capability_missing" => "broker_capability_missing",
            _ => "provider_unavailable",
        })?;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        if *state.shutdown.borrow() {
            return Err(RETRY.into());
        }
        let current = store
            .managed_call(&record.placement.parent_session_id, &record.call_id)
            .await
            .map_err(|_| RETRY)?
            .ok_or("call_unavailable")?;
        if current.revision != record.revision {
            return Err(RETRY.into());
        }
        if state
            .hub
            .session_info(&record.placement.parent_session_id)
            .is_none_or(|parent| parent.meta.closing)
        {
            return Err("parent_unavailable".into());
        }
        if matches!(
            state.hub.status(child),
            Some(Status::Crashed | Status::Interrupted)
        ) {
            // Startup refusal (for example memory admission or authentication)
            // is not evidence that the requested preset is unsupported.
            let detail = state.hub.latest_crash_detail(child);
            let code = match detail.as_deref() {
                Some("account_busy") => "account_busy",
                Some("account_purge_in_progress") => "account_purge_in_progress",
                Some("broker_capability_missing") => "broker_capability_missing",
                Some("containment_unavailable") => "containment_unavailable",
                _ => "provider_startup_failed",
            };
            return Err(Failure { code, detail });
        }
        if matches(
            state.supervisor.observed_configuration(child).as_ref(),
            &expected,
        ) {
            return Ok(());
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(Failure {
                code: "configuration_unconfirmed",
                detail: Some(mismatch_detail(
                    state.supervisor.observed_configuration(child).as_ref(),
                    &expected,
                )),
            });
        }
        tokio::time::sleep(POLL).await;
    }
}

fn mismatch_detail(options: Option<&Value>, expected: &Value) -> String {
    let observed: serde_json::Map<String, Value> = options
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|option| {
            let key = option["id"].as_str()?;
            expected.get(key)?;
            Some((key.to_owned(), option["currentValue"].clone()))
        })
        .collect();
    format!("expected={expected}; observed={}", Value::Object(observed))
        .chars()
        .take(512)
        .collect()
}

pub(super) fn fail(code: &'static str, detail: Option<String>) -> impl FnOnce(&mut Record) {
    move |record| {
        record.state = State::Failed;
        record.error = Some(CallError::new(code, detail));
    }
}

pub(super) fn admission_failure(detail: Option<&str>) -> Option<&'static str> {
    match detail {
        Some("account_busy") => Some("account_busy"),
        Some("account_purge_in_progress") => Some("account_purge_in_progress"),
        Some("broker_capability_missing") => Some("broker_capability_missing"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_purge_start_failure_is_not_a_configuration_mismatch() {
        assert_eq!(
            admission_failure(Some("account_purge_in_progress")),
            Some("account_purge_in_progress")
        );
    }

    #[test]
    fn native_equivalence_survives_the_worker_acp_codec() {
        let value = json!({
            "id":"model", "name":"Model", "type":"select",
            "currentValue":"claude-fable-5-1", "options":[],
            "_meta":{"cowboy.dev/configuration-equivalence":{
                "schema":1,"value":"claude-fable-5-1",
                "equivalent_values":["claude-fable-5-1[1m]"]
            }}
        });
        let decoded: agent_client_protocol::v1::schema::SessionConfigOption =
            serde_json::from_value(value).unwrap();
        let observed = serde_json::to_value(decoded).unwrap();
        assert!(confirmed(&observed, &json!("claude-fable-5-1[1m]")));
        assert_eq!(observed["currentValue"], "claude-fable-5-1");
    }

    #[test]
    fn provider_equivalence_is_bound_to_the_actual_value_and_preserves_effort() {
        let expected = json!({"model":"claude-fable-5-1[1m]", "effort":"max"});
        let mut options = json!([
            {"id":"model", "currentValue":"claude-fable-5-1", "_meta":{
                "cowboy.dev/configuration-equivalence":{
                    "schema":1,"value":"claude-fable-5-1",
                    "equivalent_values":["claude-fable-5-1[1m]"]
                }
            }},
            {"id":"effort", "currentValue":"max"}
        ]);
        assert!(matches(Some(&options), &expected));
        options[1]["currentValue"] = json!("high");
        assert!(!matches(Some(&options), &expected));
        options[1]["currentValue"] = json!("max");
        options[0]["currentValue"] = json!("opus");
        assert!(!matches(Some(&options), &expected));
        options[0]["currentValue"] = json!("claude-fable-5-1");
        options[0]["_meta"]["cowboy.dev/configuration-equivalence"]["schema"] = json!(2);
        assert!(!matches(Some(&options), &expected));
        options[0].as_object_mut().unwrap().remove("_meta");
        assert!(!matches(Some(&options), &expected));
        assert!(mismatch_detail(Some(&options), &expected).contains("observed="));
        assert!(mismatch_detail(None, &expected).contains("observed={}"));
    }

    #[test]
    fn explicit_preset_needs_every_native_value_and_never_accepts_hidden_options() {
        let expected = json!({"model":"fable","effort":"max"});
        assert!(!matches(None, &expected));
        assert!(!matches(Some(&json!([])), &expected));
        assert!(!matches(
            Some(&json!([
                {"id":"model","currentValue":"opus"}, {"id":"effort","currentValue":"max"}
            ])),
            &expected
        ));
        assert!(!matches(
            Some(&json!([
                {"id":"model","currentValue":"fable"}, {"id":"effort","currentValue":"high"}
            ])),
            &expected
        ));
        assert!(matches(
            Some(&json!([
                {"id":"model","currentValue":"fable"}, {"id":"effort","currentValue":"max"}
            ])),
            &expected
        ));
        assert!(!matches(None, &json!({})));
        assert!(matches(Some(&json!([])), &json!({})));
    }

    #[test]
    fn fable_5_2_preset_confirms_advertised_and_resumed_equivalences_only() {
        let expected = json!({"model":"claude-fable-5-2[1m]", "effort":"max"});
        for (current, equivalents) in [
            ("claude-fable-5-2[1m]", json!(["claude-fable-5-2", "fable"])),
            ("claude-fable-5-2", json!(["claude-fable-5-2[1m]", "fable"])),
            ("fable", json!(["claude-fable-5-2", "claude-fable-5-2[1m]"])),
        ] {
            let options = json!([
                {"id":"model", "currentValue":current, "_meta":{
                    "cowboy.dev/configuration-equivalence":{
                        "schema":1, "value":current, "equivalent_values":equivalents
                    }
                }},
                {"id":"effort", "currentValue":"max"}
            ]);
            assert!(matches(Some(&options), &expected), "{current}");
        }
        // Default or Fable 5.1 (even with 5.1 equivalence) must never confirm Fable 5.2.
        assert!(!matches(
            Some(&json!([
                {"id":"model", "currentValue":"default"},
                {"id":"effort", "currentValue":"max"}
            ])),
            &expected
        ));
        assert!(!matches(
            Some(&json!([
                {"id":"model", "currentValue":"claude-fable-5-1", "_meta":{
                    "cowboy.dev/configuration-equivalence":{
                        "schema":1, "value":"claude-fable-5-1",
                        "equivalent_values":["claude-fable-5-1[1m]"]
                    }
                }},
                {"id":"effort", "currentValue":"max"}
            ])),
            &expected
        ));
    }
}
