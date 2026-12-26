//! Readers first. The behavior of a Provider is stored with each session, and an
//! earlier release may start on the same database again. A release that writes
//! what the earlier one refuses leaves it with sessions that it cannot launch.
//!
//! `Behavior` is what the oldest release reads that may still start. Give the
//! contract a new field or variant in one release, with a default that is not
//! written. Change this copy, and let a Provider use it, only once every release
//! that may start reads it.

use cowboy_provider_sdk::{ProviderBehaviorContract, StandardProviderSource};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)]
struct Behavior {
    schema_version: u16,
    permission: Permission,
    session: Session,
    turn_end: TurnEnd,
    configuration: Configuration,
    #[serde(default)]
    default_preferences: BTreeMap<String, Literal>,
    #[serde(default)]
    error_rules: Vec<ErrorRule>,
    #[serde(default)]
    execution: Option<Execution>,
}

#[derive(Deserialize)]
#[serde(untagged)]
#[allow(dead_code)]
enum Literal {
    String(String),
    Bool(bool),
    Integer(i64),
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Permission {
    PortableV1,
    AcpConfigFullAccessV1,
    AcpSessionModeBypassPermissionsV1,
    AcpSessionModeYoloV1,
    XaiSessionV1,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Session {
    PortableV1,
    StablePresetSystemPromptV1,
    XaiSessionV1,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum TurnEnd {
    PortableV1,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Configuration {
    PortableV1,
    AcpConfigOptionsV1,
    XaiSessionV1,
    AnthropicGatewayV1,
    OpenaiGatewayV1,
}

#[derive(Deserialize)]
#[serde(tag = "interface", rename_all = "snake_case", deny_unknown_fields)]
#[allow(dead_code)]
enum Execution {
    JsonrpcV1 { executor_digests: BTreeSet<String> },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)]
struct ErrorRule {
    when: Match,
    #[serde(default)]
    user_detail: Option<String>,
    #[serde(default)]
    classification: Option<String>,
    #[serde(default)]
    keep_worker_alive: bool,
    #[serde(default)]
    retry_once_without_visible_update: bool,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
#[allow(dead_code)]
enum Match {
    Contains { value: String },
    All { values: Vec<Match> },
    Any { values: Vec<Match> },
}

fn reads(value: Value) -> Result<(), String> {
    let read = serde_json::from_value::<Behavior>(value);
    read.map(drop).map_err(|error| error.to_string())
}

fn written(behavior: &ProviderBehaviorContract) -> Value {
    serde_json::to_value(behavior).unwrap()
}

/// Everything that a first-party Provider can make a session store.
#[test]
fn the_oldest_release_reads_what_this_one_stores() {
    for (id, source) in crate::first_party_sources::PROVIDER_SOURCES {
        let source: StandardProviderSource = serde_json::from_str(source).unwrap();
        let manifest = source.compile().unwrap();
        let backends = manifest.backends.iter().flatten();
        let runtimes = std::iter::once(&manifest.runtime).chain(backends.map(|one| &one.runtime));
        for runtime in runtimes {
            let read = reads(written(&runtime.behavior));
            assert_eq!(read, Ok(()), "{id}: read it in a release before this one");
        }
    }
    let other = written(&super::legacy_behavior("unknown"));
    assert_eq!(reads(other), Ok(()));
}

/// The copy refuses what it does not know, as that release does.
#[test]
fn the_oldest_release_refuses_what_is_new() {
    let behavior = written(&super::legacy_behavior("claude-code"));
    let mut field = behavior.clone();
    field["newer"] = json!(1);
    let mut variant = behavior.clone();
    variant["session"] = json!("newer_v1");
    let preference = |value: Value| {
        let mut newer = behavior.clone();
        newer["default_preferences"] = json!({ "model": value });
        newer
    };
    for known in [json!("a"), json!(true), json!(-1)] {
        assert_eq!(reads(preference(known)), Ok(()));
    }
    let object = preference(json!({ "id": "a" }));
    for newer in [field, variant, object, preference(json!(1.5))] {
        assert!(reads(newer.clone()).is_err());
        assert!(serde_json::from_value::<ProviderBehaviorContract>(newer).is_err());
    }
}
