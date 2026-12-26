use super::*;
use crate::{
    core::{SessionOrigin, Status, settings_keys},
    matrix_session_rules::configuration::{self, DormantChoices, Release},
    session_import::{SETTINGS, Setting},
};
use serde_json::json;

#[test]
fn every_registered_setting_agrees_with_the_original_map() {
    let hub = Hub::new();
    let mut names = settings_keys::examples();
    names.extend(
        SETTINGS
            .iter()
            .map(|(prefix, _)| format!("{prefix}legacy:session")),
    );
    let mut expected = Values::new();
    for round in 0..4 {
        let entries = names
            .iter()
            .enumerate()
            .map(|(index, name)| {
                let value = match round {
                    0 => Value::Null,
                    1 => json!(index % 2 == 0),
                    2 => json!([index, name, null]),
                    _ => json!({"name":name,"nested":{"value":index}}),
                };
                (name.clone(), value)
            })
            .collect::<Vec<_>>();
        expected.extend(entries.clone());
        hub.load_settings(entries);
        let reads = hub.full_snapshot_read_counts();
        for name in &names {
            let stored = expected.get(name).cloned();
            assert_eq!(
                hub.settings_at([name.as_str(), "missing", name.as_str()]),
                [stored.clone(), None, stored.clone()],
                "{name}"
            );
            assert_eq!(hub.setting(name), stored.filter(|v| !v.is_null()), "{name}");
        }
        assert_eq!(hub.full_snapshot_read_counts(), reads);
        assert_eq!(hub.settings_snapshot(), expected);
    }
}

#[test]
fn only_the_retained_keys_are_available_as_session_settings() {
    let hub = Hub::new();
    let mut retained = Vec::new();
    for &(prefix, kind) in SETTINGS {
        let key = RetainedKey::from_prefix(prefix);
        assert_eq!(key.is_some(), matches!(kind, Setting::Stays), "{prefix}");
        if let Some(key) = key {
            assert_eq!(key.prefix(), prefix);
            retained.push(key);
        }
    }
    let global = crate::session_import::GLOBAL_RETAINED_SETTINGS;
    assert_eq!(global.len(), 7);
    for name in global {
        assert!(RetainedKey::from_prefix(name).is_none());
        assert!(
            include_str!("../../portolan/settings.txt")
                .lines()
                .any(|key| key == *name)
        );
    }
    assert_eq!(retained.len(), 40);
    for name in settings_keys::examples() {
        assert_eq!(RetainedKey::from_prefix(&name), None);
    }
    assert_eq!(RetainedKey::from_prefix(""), None);
    let keys: [RetainedKey; 40] = retained.try_into().unwrap();
    let id = "old:session";
    assert_eq!(hub.retained_settings(id, keys), [const { None }; 40]);
    let mut expected = Values::new();
    for key in keys {
        let prefix = key.prefix();
        expected.insert(format!("{prefix}session"), json!("another session"));
        expected.insert(format!("{prefix}{id}"), json!({"value":prefix}));
    }
    let reads = hub.full_snapshot_read_counts();
    for value in [None, Some(Value::Null), Some(json!(false))] {
        if let Some(value) = value {
            for key in keys {
                expected.insert(format!("{}{id}", key.prefix()), value.clone());
            }
        }
        hub.load_settings(expected.clone().into_iter().collect());
        let original = keys.map(|key| expected.get(&format!("{}{id}", key.prefix())).cloned());
        assert_eq!(hub.retained_settings(id, keys), original);
        assert_eq!(hub.retained_settings("missing", keys), [const { None }; 40]);
    }
    assert_eq!(hub.full_snapshot_read_counts(), reads);
}

#[test]
fn updates_and_restore_share_the_same_values_without_a_second_cache() {
    let hub = Hub::new();
    let prefix = settings_keys::SESSION_SIDEBAR_DETACHED_PREFIX;
    let key = RetainedKey::from_prefix(prefix).unwrap();
    let name = format!("{prefix}s");
    hub.set_setting(name.clone(), json!(true));
    assert_eq!(hub.retained_settings("s", [key]), [Some(json!(true))]);
    hub.with_settings_mut(|map| {
        map.insert(name.clone(), Value::Null);
    });
    assert_eq!(hub.setting(&name), None);
    assert_eq!(hub.retained_settings("s", [key]), [Some(Value::Null)]);
    let restored = Hub::new();
    restored.load_settings(hub.settings_snapshot().into_iter().collect());
    assert_eq!(restored.retained_settings("s", [key]), [Some(Value::Null)]);
    restored.load_settings(vec![(name.clone(), json!(false))]);
    assert_eq!(
        restored.retained_settings("s", [key]),
        [restored.setting(&name)]
    );
}

fn fixture(provider: &str) -> Hub {
    let hub = Hub::new();
    hub.create_local_session(
        "s".into(),
        provider.into(),
        "/tmp".into(),
        "title".into(),
        SessionOrigin::Web,
        false,
    );
    hub
}

/// Evaluate the original expressions directly on the locked fields. Comparing
/// two wrappers around the same new reader would miss a changed source.
fn compare_views(hub: &Hub) {
    let (display, report, raw, selected, current) = {
        let sessions = hub.inner.sessions.lock();
        let s = &sessions["s"];
        let release = Release {
            digest: s.meta.provider_generation_digest.clone(),
            login: s.meta.provider_auth_generation,
        };
        let dormant = s.meta.status == Status::Exited && !s.in_flight;
        let raw = s.config_options.as_ref();
        let prefs = &s.config_preferences;
        let behavior = super::super::configuration_behavior(
            &s.meta.provider,
            s.meta.provider_behavior.as_ref(),
        );
        let project = |options| crate::managed_config::projected_options(&behavior, prefs, options);
        let display = project(
            s.config_previews
                .displayed(raw, prefs, dormant.then_some(&release)),
        );
        let report = project(s.config_previews.stored(raw, prefs));
        let current = ["model", "mode", "explicit_null", "absent"].map(|id| {
            let value = prefs
                .get(id)
                .or_else(|| configuration::find(raw?, id).and_then(configuration::current_value));
            (id, value.cloned())
        });
        (display, report, raw.cloned(), prefs.clone(), current)
    };
    assert_eq!(hub.config_options("s"), display);
    assert_eq!(hub.reported_config_options("s"), report);
    assert_eq!(hub.persisted_config_options("s"), raw);
    assert_eq!(hub.config_preferences("s"), Some(selected));
    for (id, value) in current {
        assert_eq!(hub.current_config_value("s", id), value, "{id}");
    }
}

#[test]
fn defaults_previews_reports_and_dormant_options_match_the_original_views() {
    for provider in ["codex", "claude-code", "antigravity", "unknown"] {
        let hub = fixture(provider);
        assert_eq!(hub.config_options("missing"), None);
        assert_eq!(hub.reported_config_options("missing"), None);
        compare_views(&hub);
        let report = json!([
            {"id":"model","category":"model","currentValue":"old","options":[{"value":"old"}]},
            {"id":"mode","current_value":false},
            {"id":"explicit_null","currentValue":"fallback"}
        ]);
        {
            let mut sessions = hub.inner.sessions.lock();
            let s = sessions.get_mut("s").unwrap();
            s.config_preferences = json!({"model":"chosen","explicit_null":null});
            s.config_previews.initial = Some(report.clone());
        }
        compare_views(&hub);
        for (status, in_flight, login) in [
            (Status::Exited, false, Some(1)),
            (Status::Exited, true, Some(1)),
            (Status::Running, false, Some(1)),
            (Status::Exited, false, Some(2)),
        ] {
            {
                let mut sessions = hub.inner.sessions.lock();
                let s = sessions.get_mut("s").unwrap();
                s.meta.status = status;
                s.in_flight = in_flight;
                s.meta.provider_auth_generation = login;
                s.config_options = Some(report.clone());
                s.config_previews.dormant = Some(DormantChoices {
                    release: Release {
                        digest: s.meta.provider_generation_digest.clone(),
                        login: Some(1),
                    },
                    choices: [(
                        "model".into(),
                        vec![json!({"value":"extra","name":"Extra"})],
                    )]
                    .into(),
                });
            }
            compare_views(&hub);
        }
    }
}

#[test]
fn both_projected_lists_filter_after_unlocking_and_leave_the_report_alone() {
    let hub = fixture("codex");
    let report = json!([{"id":"model","currentValue":"offered"}]);
    hub.inner
        .sessions
        .lock()
        .get_mut("s")
        .unwrap()
        .config_options = Some(report.clone());
    let owner = std::sync::Arc::downgrade(&hub.inner);
    hub.set_config_option_filter(std::sync::Arc::new(move |meta, value| {
        assert!(owner.upgrade().unwrap().sessions.try_lock().is_some());
        *value = json!({"filtered":meta.id});
    }));
    let shown = Some(json!({"filtered":"s"}));
    assert_eq!(hub.config_options("s"), shown);
    assert_eq!(hub.reported_config_options("s"), shown);
    assert_eq!(hub.persisted_config_options("s"), Some(report));
}
