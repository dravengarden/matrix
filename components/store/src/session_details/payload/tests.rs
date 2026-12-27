use super::{metadata::*, *};
use crate::session_binding::{self, Release};
use crate::store::policy_profiles::snapshot::{Scope as PolicyScope, Snapshot};
use crate::store::policy_profiles::{EffectivePolicy, Floor, Input};
use serde_json::json;

impl From<Scope> for PolicyScope {
    fn from(value: Scope) -> Self {
        Self {
            owner: value.owner,
            session: value.session,
            incarnation: value.incarnation,
            placement: value.placement,
            agent_no: value.agent_no,
            agent: value.agent,
            revision: value.revision,
        }
    }
}

fn verify(target: Scope, evidence: PolicyEvidence<'_>) -> Result<()> {
    match evidence {
        PolicyEvidence::Bound { digest, snapshot } => {
            Snapshot::verify(&target.into(), digest, snapshot)?;
        }
        PolicyEvidence::Pending {
            inputs,
            bound_digest,
        } => {
            let (pins, floors) = serde_json::from_str(inputs)?;
            let expected = Snapshot::admit(target.into(), pins, floors)?;
            if let Some(digest) = bound_digest {
                ensure!(expected.encode()?.0 == digest, "intent differs from policy");
            }
        }
    }
    Ok(())
}

fn identity(session: &str) -> Identity {
    Identity {
        session: session.into(),
        incarnation: 17,
        owner: "local".into(),
    }
}

fn binding() -> Binding {
    Binding {
        agent_no: 10,
        release: Release {
            version: Some("new".into()),
            digest: Some("release".into()),
            behavior: Some(json!({"future":7})),
        },
        auth_generation: Some(3),
        execution: Some(json!({"target":1})),
        cwd: "/project".into(),
        native_id: Some("active".into()),
        colocated_failure: None,
        colocated_request: None,
        cleared_natives: None,
        reload_rollback: None,
        auth_recovery: None,
        update_when_idle: None,
        mcp: Some(json!({"sentinel":true})),
    }
}

fn agent(n: i64, state: &str) -> Row {
    let mut row: Row = AGENTS
        .columns
        .iter()
        .map(|&field| (field.to_owned(), Value::Null))
        .collect();
    row.extend(
        json!({
            "agent_no":n,"state":state,"created_at_ms":17,"provider":"former",
            "provider_account_id":"old","provider_version":"old","provider_generation_digest":"old",
            "provider_auth_generation":1,"provider_behavior":"{ \"v\": 1.0 }",
            "execution_binding":"{}","config_preferences":"{ \"old\":true }",
            "agent_session_id":"retained","unknown":{"raw":"opaque"}
        })
        .as_object()
        .unwrap()
        .clone(),
    );
    row
}

fn image() -> Payload {
    let mut columns: BTreeMap<String, Value> = FROZEN
        .iter()
        .chain(COLUMNS)
        .chain(OBSERVED)
        .map(|&name| (name.to_owned(), Value::Null))
        .collect();
    columns.extend(
        json!({
            "id":"one","created_at_ms":17,"machine_id":"place","provider":"current",
            "provider_account_id":"default","system":0,"origin":"manual",
            "config_options":"[ 1.00 ]","last_usage":"{ \"value\": 2.00 }"
        })
        .as_object()
        .unwrap()
        .clone(),
    );
    let groups = TABLES
        .iter()
        .map(|&table| {
            if table == AGENTS {
                return vec![agent(1, "retired"), agent(10, "active")];
            }
            let rows = if table == SEGMENTS {
                json!([{"start_seq":0,"agent_no":1},{"start_seq":12,"agent_no":10}])
            } else if table == ACTIVE_SPEC {
                json!([{"active_spec_id":"draft","updated_at_ms":7}])
            } else if table == COMPLETIONS {
                json!([{"context_generation":0,"message_id":"m","before_seq":8,"created_at_ms":20},
                {"context_generation":1,"message_id":"m","before_seq":15,"created_at_ms":22}])
            } else {
                json!([])
            };
            serde_json::from_value(rows).unwrap()
        })
        .collect();
    Payload {
        details: Details::of(&columns, &BTreeMap::new(), groups).unwrap(),
        revision: 4,
        retained: Retained(
            SETTINGS
                .iter()
                .map(|&prefix| {
                    (
                        prefix,
                        Entry {
                            revision: 9,
                            explicit: None,
                            inherited: Some(json!({"base":1})),
                        },
                    )
                })
                .collect(),
        ),
        references: vec!["object-a".into(), "object-b".into()],
    }
}

fn group(image: &mut Payload, table: Table) -> &mut Vec<Row> {
    &mut image.details.rows[TABLES.iter().position(|&t| t == table).unwrap()]
}

#[test]
fn state_payload_round_trip_and_active_copy() {
    let projection = Projection {
        verify,
        identity: &identity("one"),
        binding: &binding(),
        preferences: &json!({"theme":"chosen"}),
    };
    let original = image();
    let home = projection.import(original.clone()).unwrap();
    let rows = home.details.rows_of(AGENTS);
    assert!(COPIED.iter().all(|key| !rows[1].contains_key(*key)));
    assert_eq!(
        rows[0],
        original.details.rows_of(AGENTS)[0],
        "retired row changed"
    );
    let returned = projection.restore(home.clone()).unwrap();
    let active = &returned.details.rows_of(AGENTS)[1];
    assert_eq!(active["provider"], "current", "stale active provider");
    assert_eq!(active["provider_account_id"], "default");
    assert_eq!(active["provider_version"], "new");
    assert_eq!(active["provider_generation_digest"], "release");
    assert_eq!(active["provider_auth_generation"], 3);
    assert_eq!(active["provider_behavior"], r#"{"future":7}"#);
    assert_eq!(active["execution_binding"], r#"{"target":1}"#);
    assert_eq!(active["config_preferences"], r#"{"theme":"chosen"}"#);
    assert_eq!(active["agent_session_id"], "active");
    assert_eq!(active["unknown"]["raw"], "opaque");
    assert_eq!(returned.details.rows_of(AGENTS)[0], rows[0]);
    for &table in TABLES {
        if table != AGENTS {
            assert_eq!(
                returned.details.rows_of(table),
                original.details.rows_of(table)
            );
        }
    }
    assert_eq!(returned.details.observed, original.details.observed);
    let again = projection.import(returned).unwrap();
    assert!(differences(&home, &again).is_empty());
    assert!(home == again);
    let mut lost = home.clone();
    group(&mut lost, AGENTS)[0].remove("agent_session_id");
    let report = differences(&home, &lost);
    assert!(
        report
            .iter()
            .any(|path| path.ends_with(".agent_session_id"))
    );
    assert!(!report.join(" ").contains("retained"));
    assert!(projection.restore(lost).is_err());
    let mut wrong = original.clone();
    wrong
        .details
        .frozen
        .insert("owner_user_id", json!("different"));
    assert!(projection.import(wrong).is_err());
    for &table in TABLES {
        let mut bad = original.clone();
        let rows = group(&mut bad, table);
        if let Some(first) = rows.first().cloned() {
            rows.push(first);
            assert!(projection.import(bad).is_err());
        }
    }
    let mut bad = original.clone();
    group(&mut bad, SEGMENTS)[1]["agent_no"] = json!(2);
    assert!(projection.import(bad).is_err());
    let mut bad = original.clone();
    bad.details.rows.pop();
    assert!(projection.import(bad).is_err());
    let mut bad = original;
    bad.details.observed.remove("config_options");
    assert!(projection.import(bad).is_err());
}

fn intent() -> Row {
    use Input::{
        Agent, Credential, Global, Grant, Identity as Principal, Runtime, RuntimeCapabilities,
        RuntimeMachine, User, Vendor, Workspace, WorkspaceCapabilities, WorkspaceMachine,
    };
    let floors: Vec<_> = [
        Global,
        Vendor,
        Principal,
        Credential,
        Grant,
        RuntimeMachine,
        WorkspaceMachine,
        RuntimeCapabilities,
        WorkspaceCapabilities,
        Runtime,
        User,
        Agent,
        Workspace,
    ]
    .into_iter()
    .map(|kind| Floor {
        kind,
        id: "source".into(),
        revision: 1,
        policy: EffectivePolicy::default(),
    })
    .collect();
    let inputs = json!([[], floors]).to_string();
    json!({"owner_user_id":"local","agent_id":"agent","agent_revision":5,
        "required_policy_schema":1,"inputs":inputs})
    .as_object()
    .unwrap()
    .clone()
}

#[test]
fn incomplete_binding_and_lost_references_are_visible() {
    let mut missing = binding();
    missing.release.digest = None;
    let projection = Projection {
        verify,
        identity: &identity("one"),
        binding: &missing,
        preferences: &json!({}),
    };
    assert!(projection.import(image()).is_err());
    let before = image();
    let mut changed = before.clone();
    changed.references.pop();
    changed.revision += 1;
    assert_eq!(differences(&before, &changed), ["revision", "references"]);
}

#[test]
fn pending_and_bound_policy_keep_their_scope() {
    let mut b = binding();
    b.agent_no = 1;
    let projection = Projection {
        verify,
        identity: &identity("one"),
        binding: &b,
        preferences: &json!({}),
    };
    let mut pending = image();
    group(&mut pending, AGENTS).truncate(1);
    group(&mut pending, AGENTS)[0]["state"] = json!("active");
    group(&mut pending, SEGMENTS).truncate(1);
    pending
        .details
        .columns
        .insert("required_policy_schema", json!(1));
    assert!(projection.import(pending.clone()).is_err());
    let row = intent();
    group(&mut pending, POLICY).push(row.clone());
    let home = projection.import(pending.clone()).unwrap();
    let restored = projection.restore(home).unwrap();
    assert_eq!(restored.details.rows_of(POLICY), std::slice::from_ref(&row));
    let mut wrong = pending.clone();
    group(&mut wrong, POLICY)[0]["owner_user_id"] = json!("another");
    assert!(projection.import(wrong).is_err());
    let mut wrong = pending.clone();
    group(&mut wrong, POLICY).push(row.clone());
    assert!(projection.import(wrong).is_err());
    let (pins, inputs) = serde_json::from_str(row["inputs"].as_str().unwrap()).unwrap();
    let target = scope(&pending.details, projection.identity, &row, 1).unwrap();
    let (digest, raw) = Snapshot::admit(target.into(), pins, inputs)
        .unwrap()
        .encode()
        .unwrap();
    let active = &mut group(&mut pending, AGENTS)[0];
    active["agent_id"] = json!("agent");
    active["agent_revision"] = json!(5);
    active["policy_digest"] = json!(digest);
    active["policy_snapshot"] = json!(raw);
    group(&mut pending, POLICY).clear();
    let checked = projection.import(pending.clone()).unwrap();
    assert_eq!(checked.details.rows_of(AGENTS)[0]["policy_snapshot"], raw);
    group(&mut pending, AGENTS)[0]["policy_digest"] = json!("wrong");
    assert!(projection.import(pending).is_err());
}

#[test]
fn state_settings_distinguish_absent_null_and_revision() {
    let mut payload = image();
    let projection = Projection {
        verify,
        identity: &identity("one"),
        binding: &binding(),
        preferences: &json!({}),
    };
    let mut foreign: BTreeMap<_, _> = session_binding::SETTINGS
        .iter()
        .map(|&k| (k, json!("binding")))
        .collect();
    foreign.insert("context", json!("receipt"));
    foreign.insert("fork", json!("other"));
    let mut all = foreign.clone();
    assert_eq!(SETTINGS.len(), 32);
    for (i, &prefix) in SETTINGS.iter().enumerate() {
        let absent = &payload.retained.0[prefix];
        assert!(absent.explicit.is_none());
        assert_eq!(absent.effective(), Some(&json!({"base":1})));
        let cleared = payload
            .retained
            .replace(prefix, absent, Some(Value::Null))
            .unwrap();
        assert_eq!(
            cleared.0[prefix].effective(),
            Some(&Value::Null),
            "null lost for {prefix}"
        );
        assert!(cleared.replace(prefix, absent, None).is_err());
        let latest = &cleared.0[prefix];
        assert_eq!(latest.revision, 10);
        let deleted = cleared.replace(prefix, latest, None).unwrap();
        assert!(deleted.0[prefix].explicit.is_none());
        assert!(
            deleted.replace(prefix, absent, None).is_err(),
            "stale CAS after removal"
        );
        let value = if i % 2 == 0 {
            Value::Null
        } else {
            json!({"future":[i],"ref":"object-a","lineage":"prior"})
        };
        payload.retained = cleared
            .replace(prefix, latest, Some(value.clone()))
            .unwrap();
        all.insert(prefix, value);
    }
    let cols = payload
        .details
        .frozen
        .iter()
        .chain(&payload.details.columns)
        .chain(&payload.details.observed)
        .map(|(&k, v)| (k.to_owned(), v.clone()))
        .collect();
    let settings = all
        .iter()
        .map(|(&k, v)| (k.to_owned(), v.clone()))
        .collect();
    payload.details = Details::of(&cols, &settings, payload.details.rows).unwrap();
    assert_eq!(payload.details.settings, payload.retained.explicit());
    assert!(
        foreign
            .keys()
            .all(|k| !payload.details.settings.contains_key(k))
    );
    let home = projection.import(payload.clone()).unwrap();
    let returned = projection.restore(home.clone()).unwrap();
    assert!(returned.retained == payload.retained);
    assert_eq!(returned.details.settings, payload.details.settings);
    assert_eq!(returned.references, payload.references);
    for &prefix in SETTINGS {
        let mut lost = home.clone();
        lost.retained.0.remove(prefix);
        assert!(projection.restore(lost).is_err());
        let mut lost = home.clone();
        lost.details.settings.remove(prefix);
        assert!(projection.restore(lost).is_err());
    }
    for &key in foreign.keys() {
        assert!(
            payload
                .retained
                .replace(key, &payload.retained.0[SETTINGS[0]], None)
                .is_err()
        );
    }
}

fn checked(id: &str) -> Checked {
    Checked {
        identity: identity(id),
        revisions: Revisions {
            actor: 1,
            details: 2,
            binding: 3,
        },
        draft_revision: Some(9),
        committed: Some(DraftReceipt {
            operation: "edit".into(),
            draft_revision: 9,
        }),
    }
}

fn edit(id: &str) -> Request {
    Request {
        identity: identity(id),
        operation: "edit".into(),
        observed: checked(id).revisions,
        actor: ActorChange {
            title: Some("new".into()),
            preferences: Some(json!({"pref":1})),
            clear_draft: checked(id).committed,
        },
        details: DetailChange {
            workspace: Some([json!("id"), json!("name"), Value::Null]),
            review: Some(Value::Null),
        },
        cwd: Some("/new".into()),
    }
}

#[test]
fn state_batch_reports_each_outcome() {
    let mut current: BTreeMap<_, _> = [
        "one", "two", "three", "four", "five", "six", "seven", "eight", "nine",
    ]
    .into_iter()
    .map(|id| (id.to_owned(), checked(id)))
    .collect();
    current.get_mut("one").unwrap().revisions.binding += 1;
    current.get_mut("three").unwrap().committed = None;
    current.get_mut("four").unwrap().draft_revision = Some(10);
    current.get_mut("five").unwrap().revisions.actor += 1;
    current.get_mut("six").unwrap().revisions.details += 1;
    current.get_mut("seven").unwrap().identity.incarnation += 1;
    current
        .get_mut("eight")
        .unwrap()
        .committed
        .as_mut()
        .unwrap()
        .operation = "another".into();
    let requests = [
        "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "nine", "held",
    ]
    .map(edit);
    let outcomes = batch(&current, requests.to_vec());
    assert_eq!(outcomes.len(), requests.len());
    assert_eq!(
        outcomes[0].1.as_ref().err(),
        Some(&Refused::StaleBinding),
        "title proposed despite stale cwd"
    );
    let valid = outcomes[1].1.as_ref().unwrap();
    assert!(*valid == requests[1]);
    assert_eq!(valid.actor.title.as_deref(), Some("new"));
    assert_eq!(valid.cwd.as_deref(), Some("/new"));
    assert_eq!(valid.details.review, Some(Value::Null));
    let expected = [
        Refused::UnprovedClear,
        Refused::UnprovedClear,
        Refused::StaleActor,
        Refused::StaleDetails,
        Refused::WrongScope,
        Refused::UnprovedClear,
        Refused::Duplicate,
        Refused::Duplicate,
        Refused::Unavailable,
    ];
    for ((id, result), reason) in outcomes[2..].iter().zip(expected) {
        assert_eq!(result.as_ref().err(), Some(&reason), "{id}");
    }
    // Apply only the proposed lanes to a fixture after an independent library edit.
    let mut view = json!({"folder":"concurrent","title":"before","cwd":"/old"});
    for (id, change) in outcomes {
        if let Ok(patch) = change {
            assert_eq!(id, "two");
            view["title"] = json!(patch.actor.title);
            view["cwd"] = json!(patch.cwd);
        }
    }
    assert_eq!(
        view,
        json!({"folder":"concurrent","title":"new","cwd":"/new"})
    );
}

#[test]
fn state_creation_keeps_original_identity() {
    let scope = identity("one");
    let original = Creation {
        destination: scope.clone(),
        origin: Origin::Fork(identity("source")),
        operation: "request".into(),
        provider: "claude-code".into(),
        input: b"original".to_vec(),
    };
    let prior = || History::Committed(&original);
    let mut changed = original.clone();
    changed.input.push(0);
    assert!(
        changed.plan(&scope, prior()).is_err(),
        "changed input reused the operation"
    );
    changed = original.clone();
    changed.operation = "other".into();
    assert!(changed.plan(&scope, prior()).is_err());
    changed = original.clone();
    changed.origin = Origin::Continue(identity("other"));
    assert!(changed.plan(&scope, prior()).is_err());
    changed = original.clone();
    changed.destination.incarnation += 1;
    assert!(changed.plan(&scope, History::Pristine).is_err());
    changed = original.clone();
    changed.destination.owner = "different".into();
    assert!(
        changed
            .plan(&changed.destination, History::Pristine)
            .is_err()
    );
    let mut routes = Vec::new();
    for history in [
        History::Pristine,
        History::Open,
        History::Uncertain,
        prior(),
        prior(),
    ] {
        if let Ok(route) = original.plan(&scope, history) {
            routes.push(route);
        }
    }
    assert_eq!(routes, [Route::Hub, Route::Recorded, Route::Recorded]);
    let mut other = original.clone();
    other.provider = "fixture".into();
    for origin in [
        Origin::New,
        Origin::Continue(identity("parent")),
        original.origin.clone(),
    ] {
        other.origin = origin;
        assert_eq!(
            other.plan(&scope, History::Pristine).unwrap(),
            Route::RegisterMain
        );
        assert!(other.plan(&scope, History::Open).is_err());
        assert!(other.plan(&scope, History::Uncertain).is_err());
        assert_eq!(
            other.plan(&scope, History::Committed(&other)).unwrap(),
            Route::Recorded
        );
    }
}
