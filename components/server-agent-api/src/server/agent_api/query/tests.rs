use super::*;
use adapters::card;
use eval::Snapshot;

fn fixture(source: &str) -> Snapshot {
    let mut s = Snapshot::default();
    if source == "main" {
        s.meta = json!({"acceptedRev":2,"mainRev":1,"pushRev":null,"sync":"export_pending"})
    }
    s.insert(card(
        "agent",
        "a",
        if source == "live" { "A.one" } else { "Old" },
        "ok",
        json!({"runtime":"codex","usable":true}),
        vec!["account:x".into()],
    ));
    s.insert(card(
        "agent",
        "b",
        "Beta",
        "blocked",
        json!({"usable":false}),
        vec![],
    ));
    s.insert(card("account", "x", "Public", "ok", json!({}), vec![]));
    s.insert(card("session", "s", "Session", "ok", json!({}), vec![]));
    s.facets.insert(
        ("session:s".into(), "stream".into()),
        json!([{"position":3},{"position":4},{"position":5}]),
    );
    s
}
pub(super) fn evaluate(q: Value, scope: &str) -> Result<Value> {
    let p = plan::parse(q)?;
    if p.q["describe"].is_string() {
        return schema::describe(&p, Profile::ALL);
    }
    let sides = p.q["diff"]
        .as_array()
        .map_or(std::slice::from_ref(&p.q["source"]), Vec::as_slice);
    eval::execute(
        scope,
        &p,
        &sides
            .iter()
            .map(|s| fixture(s.as_str().unwrap()))
            .collect::<Vec<_>>(),
    )
}
#[test]
fn tasks_v1() {
    let tasks: Vec<Value> = serde_json::from_str(include_str!("tasks-v1.json")).unwrap();
    assert_eq!(tasks.len(), 40);
    for task in tasks {
        let actual = evaluate(task["q"].clone(), "caller").unwrap_or_else(problem);
        let value = actual
            .pointer(task["path"].as_str().unwrap())
            .unwrap_or_else(|| panic!("{task} {actual}"));
        if task["id"].as_str().unwrap().starts_with("1.") && task["path"] == "" {
            assert!(
                value
                    .as_str()
                    .unwrap()
                    .contains(task["expected"].as_str().unwrap()),
                "{task} {value}"
            );
        } else {
            assert_eq!(value, &task["expected"], "{task} {actual}")
        }
    }
}
#[test]
fn bounded_discovery_and_cards() {
    for k in KINDS {
        let describe = evaluate(json!({"describe":k.name}), "user").unwrap();
        assert!(describe.as_str().unwrap().len() <= 1536);
        for facet in schema::facets(k) {
            let text = evaluate(json!({"describe":k.name,"facet":facet}), "user").unwrap();
            assert!(text.as_str().unwrap().len() <= 2048)
        }
        let v = card(k.name, "a", "Bearer abc", "ok", json!({}), vec![]);
        assert_eq!(v["name"], "[redacted]");
        assert!(v.to_string().len() < 2048);
    }
    for (topic, cap) in [("query", 1024), ("cards", 1536)] {
        let h = crate::agent_api::help(topic, &crate::agent_api::HelpExposure::ALL).unwrap();
        assert!(h.to_string().len() <= cap)
    }
    assert_eq!(cowboy::portolan::cards::sections("machine").count(), 45);
    assert_eq!(cowboy::portolan::cards::sections("service").count(), 77);
}
#[test]
fn cursor_binding() {
    for mut q in [
        json!({"from":"agent","take":1}),
        json!({"ref":"session:s","facet":"stream","take":1}),
    ] {
        let page = evaluate(q.clone(), "owner").unwrap();
        q["cursor"] = page["next"].clone();
        assert_ne!(evaluate(q.clone(), "owner").unwrap(), page);
        assert_eq!(evaluate(q.clone(), "other"), Err("invalid_cursor"));
        q["cursor"] = json!("forged");
        assert_eq!(evaluate(q, "owner"), Err("invalid_cursor"));
    }
}
#[test]
fn reservations() {
    let b = Budget::default();
    let q = || plan::parse(json!({"from":"agent","take":1,"cursor":"x"}));
    b.reserve("loop", &[q(), q()]).unwrap();
    assert_eq!(
        b.reserve("loop", &[q()]).unwrap_err()["error"],
        "E-PAGE-LOOP"
    );
    let b = Budget::default();
    let plans = (0..11)
        .map(|_| plan::parse(json!({"describe":"domains"})))
        .collect::<Vec<_>>();
    assert_eq!(b.reserve("batch", &plans).unwrap_err()["error"], EXPENSIVE);
    for _ in 0..60 {
        Budget::default()
            .reserve("rolling", &[Err(INVALID)])
            .unwrap()
    }
    let refused = Budget::default().reserve("rolling", &[q()]).unwrap_err();
    assert_eq!(refused["status"], 429);
    assert!(refused["Retry-After"].as_u64().unwrap() > 0);
}
#[test]
fn drift_priority() {
    let mut e = json!({});
    for key in [
        "definition_drift",
        "pending_activation",
        "runtime_override",
        "policy_narrowing",
        "external_unavailability",
    ] {
        e[key] = json!(true);
        assert_eq!(eval::cause(&e), key);
    }
}

async fn controller_cards(url: Option<&str>) {
    use super::super::{Bridge, Grant, Host, Ledger};
    use crate::{core::Hub, server::capability_exposure::test_support::Fixture};
    use std::{sync::Arc, time::Duration};
    let f = Fixture::with_hub_url(Arc::new(Bridge), Hub::new(), "p4-controller", url, None).await;
    let meta = f.add("p4-parent", "codex", false).await;
    let state = &f.state;
    // The default fixture principal lacks the Account reader. Verify denial
    // before granting the same owner role used by the product API fixtures.
    let grant = Grant {
        grant_id: "grant-cards".into(),
        parent_session_id: meta.id.clone(),
        agent_api: true,
        agent_actions: false,
        mcp: false,
    };
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let connection = state
        .machine_control
        .install("hawk".into(), "epoch".into(), true, 70, tx);
    let ledger =
        Ledger::for_parent(state.store.clone().unwrap(), &state.service_id, &meta).unwrap();
    let make_host = || SessionHost {
        state,
        connection: &connection,
        grant: &grant,
        meta: &meta,
        ledger: &ledger,
        query_budget: Default::default(),
        exposure: crate::agent_api::HelpExposure::ALL,
        observed_ops: Default::default(),
        observed_skills: Default::default(),
        observed_help_topic: Default::default(),
        observed_paginated: Default::default(),
        reserved_relays: Default::default(),
        unresolved_notice_settlements: Default::default(),
    };
    let denied = make_host()
        .call(
            "query.batch",
            json!({"queries":[{"from":"account"}]}),
            Duration::from_secs(10),
        )
        .await
        .unwrap();
    assert_eq!(denied, json!([{"error":"not_found"}]));
    assert_eq!(state.query_release(), Profile::OFF);
    *state.query_fixture.write() = Profile::ALL;
    let viewer = make_host();
    assert_eq!(viewer.query_profile().await, Profile::ALL.scoped(false));
    assert_eq!(
        viewer
            .call(
                "query.batch",
                json!({"queries":[{"from":"account"}]}),
                Duration::from_secs(1)
            )
            .await
            .unwrap(),
        denied
    );
    state.hub.set_setting(
        crate::admin::PERMISSIONS_SETTING.into(),
        json!({"default_role":"owner","grants":[]}),
    );
    let failing = make_host();
    let missing = json!({"source":"proposal/missing","ref":"agent:a"});
    let failed = failing
        .call(
            "query.batch",
            json!({"queries":[{"ref":"service:controller"},missing]}),
            Duration::from_secs(2),
        )
        .await
        .unwrap();
    assert_eq!(failed[0]["error"], "source_unavailable");
    assert!(failing.query_budget.used() >= 8);
    let oversized = make_host();
    let refused = oversized
        .call(
            "query.batch",
            json!({"queries":vec![missing;11]}),
            Duration::from_secs(2),
        )
        .await
        .unwrap();
    assert_eq!(refused[0]["error"], EXPENSIVE);
    assert_eq!(oversized.query_budget.used(), 0);
    for k in KINDS.chunks(4) {
        let queries = k
            .iter()
            .map(|kind| json!({"from":kind.name,"take":1}))
            .collect::<Vec<_>>();
        let host = make_host();
        let results = host
            .call(
                "query.batch",
                json!({"queries":queries}),
                Duration::from_secs(10),
            )
            .await
            .unwrap();
        for (kind, row) in k.iter().zip(results.as_array().unwrap()) {
            assert!(row["items"].is_array(), "{}: {row}", kind.name);
            if kind.name == "session" {
                assert_eq!(row["total"], 1)
            }
        }
    }
    let host = make_host();
    let rows=host.call("query.batch",json!({"queries":[{"ref":"session:p4-parent"},{"ref":"session:absent"},{"ref":"service:controller","facet":"automations"}]}),Duration::from_secs(10)).await.unwrap();
    assert_eq!(rows[0]["facts"]["runtime"], "codex", "{rows}");
    assert_eq!(rows[1], problem("not_found"));
    assert!(
        rows[2]["data"]["enabled"]["effective"].is_boolean(),
        "{rows}"
    );
    let auth = crate::server::AuthenticatedProductRequest {
        principal: crate::product_auth::ProductPrincipal {
            user_id: meta.owner_user_id.clone().unwrap(),
            username: "owner".into(),
            role: crate::admin::AdminRole::Owner,
        },
        caller: crate::prompt_origin::RequestCaller::Person,
        cookie_session: None,
        device_identity: None,
        permissions: None,
    };
    let ui = |body: &'static str| {
        product_query(
            axum::extract::State(state.clone()),
            axum::extract::Extension(auth.clone()),
            axum::extract::Path(meta.id.clone()),
            body.into(),
        )
    };
    let query = json!({"from":"machine","take":1});
    let mcp = make_host()
        .call(
            "query.batch",
            json!({"queries":[query]}),
            Duration::from_secs(10),
        )
        .await
        .unwrap();
    let independent = catalog_query(
        axum::extract::State(state.clone()),
        axum::extract::Extension(auth.clone()),
        query.to_string().into(),
    )
    .await;
    let bytes = axum::body::to_bytes(independent.into_body(), 8192)
        .await
        .unwrap();
    let product: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(product["items"], mcp[0]["items"]);
    assert!(product["items"].is_array());
    let response = ui(r#"{"ref":"session:p4-parent"}"#).await;
    assert_eq!(response.status(), 200);
    let body = axum::body::to_bytes(response.into_body(), 8192)
        .await
        .unwrap();
    assert_eq!(serde_json::from_slice::<Value>(&body).unwrap(), rows[0]);
    assert_eq!(
        ui(r#"{"ref":"session:p4-parent","ref":"session:absent"}"#)
            .await
            .status(),
        400
    );
    assert!(host.spill(&rows).is_none());
    let etag = &rows[0]["etag"];
    let response = host
        .call(
            "query.batch",
            json!({"queries":[{"ref":"session:p4-parent","ifRev":etag}]}),
            Duration::from_secs(10),
        )
        .await
        .unwrap();
    assert_eq!(response[0]["unchanged"], true);
    for i in 0..301 {
        f.add(&format!("s-index-{i:03}"), "codex", false).await;
    }
    let indexed=make_host().call("query.batch",json!({"queries":[{"from":"session","where":{"name":{"prefix":"s-index-"}},"take":1},{"from":"session","where":{"name":"s-index-300"},"take":1}]}),Duration::from_secs(10)).await.unwrap();
    assert_eq!(indexed[0]["total"], 301, "{indexed}");
    assert_eq!(indexed[1]["total"], 1);
    pinned_and_indexed_agents(state).await;
    *state.query_fixture.write() = Profile::verified(&["model"]);
    assert_eq!(
        host.call(
            "query.batch",
            json!({"queries":[{"from":"session"}]}),
            Duration::from_secs(1)
        )
        .await
        .unwrap(),
        denied
    );
    *state.query_fixture.write() = Profile::OFF;
    assert_eq!(ui(r#"{"from":"model"}"#).await.status(), 404);
}
#[tokio::test]
async fn sqlite_controller_cards() {
    controller_cards(None).await
}
#[tokio::test]
#[ignore = "isolated PostgreSQL gate"]
async fn postgres_controller_cards() {
    controller_cards(Some(&std::env::var("COWBOY_TEST_POSTGRES_URL").unwrap())).await
}

#[test]
fn visible_profiles_and_narrowing() {
    let basic = schema::declarations(Profile::ALL.scoped(false));
    assert!(!basic.contains("AgentCard"));
    assert!(!basic.contains("MachineSelect"));
    assert!(basic.contains("SessionCard"));
    assert!(schema::declarations(Profile::ALL).contains("MachineSelect"));
    let dir = plan::parse(json!({"describe":"domains"})).unwrap();
    assert_eq!(
        schema::describe(&dir, Profile::ALL.scoped(false)).unwrap(),
        "session call model"
    );
    let original = json!({"from":"agent","where":{"state":"ok"},"select":["rntime"],"expand":{"account":{"select":["ref"],"take":1}}});
    let suggested = narrow("unknown_field", &original)["suggested"].clone();
    assert_eq!(suggested["where"], original["where"]);
    assert_eq!(evaluate(suggested, "user").unwrap()["total"], 1);
    let invalid = json!({"from":"agent","where":{"absent":"x"}});
    assert_eq!(
        narrow("unknown_field", &invalid)["suggested"],
        json!({"describe":"agent"})
    );
}

#[test]
fn analytical_and_pull_share_a_rolling_window() {
    let session = "mixed-admission";
    for _ in 0..6 {
        analytical(session, "diagnostics.perf").unwrap();
    }
    let mut p = plan::parse(json!({"from":"agent"})).unwrap();
    p.cost.nodes = 200;
    Budget::default().reserve(session, &[Ok(p)]).unwrap();
    assert!(
        analytical(session, "diagnostics.ui_anomalies")
            .unwrap_err()
            .starts_with("http_429: Retry-After ")
    );
    let error = Budget::default()
        .reserve(session, &[plan::parse(json!({"ref":"session:s"}))])
        .unwrap_err();
    assert_eq!(error["status"], 429);
    assert!(error["Retry-After"].as_u64().unwrap() > 60);
}

#[test]
fn changed_fields_and_bulk_sync_are_scoped() {
    for sources in [json!(["accepted", "live"]), json!(["live", "accepted"])] {
        let result = evaluate(json!({"diff":sources,"kind":"agent"}), "caller").unwrap();
        let item = &result["items"][0];
        assert!(item["left"].get("kind").is_none());
        assert!(item["left"]["name"].is_string());
        assert!(item["right"]["rev"].is_string());
        assert_eq!(item["cause"], "definition_drift");
    }
    let rows = evaluate(
        json!({"ref":["agent:a","agent:hidden"],"source":"main"}),
        "caller",
    )
    .unwrap();
    assert_eq!(rows[0]["main"]["sync"], "export_pending");
    assert_eq!(rows[1], problem("not_found"));
}

#[test]
fn replacing_a_card_updates_every_index() {
    let mut s = fixture("live");
    s.insert(card("agent", "a", "Updated", "blocked", json!({}), vec![]));
    for w in [
        json!({"state":"ok"}),
        json!({"link":{"rel":"account","where":{"name":"Public"}}}),
    ] {
        let p = plan::parse(json!({"from":"agent","where":w})).unwrap();
        assert_eq!(
            eval::execute("caller", &p, std::slice::from_ref(&s)).unwrap()["total"],
            0
        );
    }
}

#[test]
fn environment_facet_is_bounded_and_reports_coverage() {
    use crate::server::execution::environment::project;
    let read = |data: Value, q: Value| {
        let mut s = fixture("live");
        s.facets
            .insert(("session:s".into(), "environment".into()), data);
        eval::execute("owner", &plan::parse(q).unwrap(), std::slice::from_ref(&s)).unwrap()
    };
    let q = json!({"ref":"session:s","facet":"environment"});
    let colocated = read(
        json!({"covered":false,"reason":"colocated_runtime"}),
        q.clone(),
    );
    assert_eq!(colocated["data"]["covered"], false);
    let target = json!({
        "schema": 1,
        "profile": "standard",
        "activation": "/private/activate.sh",
        "toolchain": {"kind":"nix","state":"failed","reason":"x".repeat(9000)},
        "resources": {"enforced":true,"memory_mib":23552,"cpu_weight":100,"tasks_max":32768},
    });
    let covered = read(project(Some(&target)), q);
    assert_eq!(covered["data"]["limits"]["memory_mib"], 23552);
    assert!(covered.to_string().len() < 8192);
    assert!(!covered.to_string().contains("/private"));
    let help = evaluate(json!({"describe":"session","facet":"environment"}), "owner").unwrap();
    assert!(help.as_str().unwrap().contains("covered"));
}

#[test]
fn zero_is_a_stream_position_and_not_an_implicit_cursor() {
    let mut s = fixture("live");
    s.facets.insert(
        ("session:s".into(), "stream".into()),
        json!([{"position":0},{"position":1}]),
    );
    let read =
        |q| eval::execute("owner", &plan::parse(q).unwrap(), std::slice::from_ref(&s)).unwrap();
    let mut q = json!({"ref":"session:s","facet":"stream","take":1});
    let first = read(q.clone());
    assert_eq!(first["data"][0]["position"], 0);
    q["cursor"] = first["next"].clone();
    assert_eq!(read(q)["data"][0]["position"], 1);
    assert_eq!(
        read(json!({"ref":"session:s","facet":"stream","since":0}))["data"][0]["position"],
        1
    );
}
#[test]
fn workspace_revisions_require_the_machine_format() {
    for bad in [
        "Bearer abc",
        "projects-credentials",
        "/vault/auth",
        "projects-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
    ] {
        assert!(!adapters::project_revision(bad));
    }
    for (prefix, n) in [("projects", 32), ("bootstrap", 64)] {
        assert!(adapters::project_revision(&format!(
            "{prefix}-{}",
            "a".repeat(n)
        )));
    }
}
#[test]
fn nested_service_paths_are_consistent() {
    let mut s = Snapshot::default();
    s.insert(card(
        "service",
        "controller",
        "Matrix",
        "ok",
        json!({}),
        vec![],
    ));
    s.facets.insert(
        ("service:controller".into(), "providers".into()),
        json!({"antigravity":{"wrap_up_steering":{"effective":false,"persisted":true}}}),
    );
    let p=plan::parse(json!({"ref":"service:controller","facet":"providers","select":["antigravity.wrap_up_steering.effective"]})).unwrap();
    assert_eq!(
        eval::execute("user", &p, &[s]).unwrap()["data"],
        json!({"antigravity":{"wrap_up_steering":{"effective":false}}})
    );
    assert!(evaluate(json!({"describe":"service","facet":"providers","pointer":"/antigravity/wrap_up_steering/type"}),"user").is_ok());
}
#[test]
fn bounded_batch_refusals_and_charged_planning() {
    let q = json!({"from":"agent","where":{"name":vec!["x".repeat(320);16],"ref":vec!["z".repeat(320);16]},"take":33});
    let error = narrow(EXPENSIVE, &q);
    assert_eq!(error["suggested"], json!({"describe":"agent"}));
    assert!(refusals(error, 16).to_string().len() < 8192);
    let b = Budget::default();
    b.reserve(
        "pin-failure",
        &[plan::parse(json!({"ref":"agent:unknown"}))],
    )
    .unwrap();
    assert!(b.extend("pin-failure", 300).is_err());
    assert_eq!(b.used(), 1);
}
#[test]
fn adapter_drifts_keep_independent_evidence() {
    for (reason, allowed, overrides, stage, cause) in [
        (
            "account_unavailable",
            false,
            true,
            true,
            "external_unavailability",
        ),
        ("runtime_policy", true, true, true, "policy_narrowing"),
        ("", true, true, true, "runtime_override"),
        ("", true, false, true, "pending_activation"),
        ("", true, false, false, "definition_drift"),
    ] {
        let mut live = Snapshot::default();
        let row = json!({"id":"a","runtime":"codex","agent_initiated":allowed,"usable":reason.is_empty(),"unusable_reason":reason});
        let staged = crate::session_context::StagedAgent {
            requested_id: None,
            requested_revision: None,
            inherited: false,
            pair: None,
            id: "a".into(),
            revision: 1,
            overrides: if overrides {
                json!({"effort":"low"})
            } else {
                json!({})
            },
            preset: None,
        };
        adapters::project_bindings(&mut live, &[row], stage.then_some(&staged)).unwrap();
        let p = plan::parse(json!({"diff":["accepted","live"],"kind":"agent"})).unwrap();
        assert_eq!(
            eval::execute("owner", &p, &[fixture("accepted"), live]).unwrap()["items"][0]["cause"],
            cause
        );
    }
}

#[test]
fn index_predicates_precede_hydration_and_runtime_is_independent() {
    let rows = || {
        (0..350)
            .map(|i| (format!("a{i}"), format!("name-{i:03}"), false))
            .collect()
    };
    for w in [
        json!({"name":{"prefix":"name-349"}}),
        json!({"name":{"gte":"name-349","lte":"name-349"}}),
        json!({"name":["name-349"],"ref":{"not":"agent:a1"}}),
    ] {
        let p = plan::parse(json!({"from":"agent","take":1,"where":w})).unwrap();
        assert_eq!(indexes::agent_keys(&p, rows()).unwrap(), ["a349"]);
    }
    let p=plan::parse(json!({"from":"agent","where":{"ref":"agent:a"},"take":1,"expand":{"runtime":{"take":1,"select":["facts.available"]}}})).unwrap();
    assert!(p.direct("agent").is_none());
    assert_eq!(indexes::agent_keys(&p, rows()).unwrap().len(), 350);
    let mut s = Snapshot::default();
    let row = |id: &str, allowed: bool| json!({"id":id,"runtime":"codex","usable":allowed,"agent_initiated":allowed});
    adapters::project_bindings(&mut s, &[row("a", false), row("b", true)], None).unwrap();
    assert_eq!(
        eval::execute("owner", &p, &[s]).unwrap()["items"][0]["expand"]["runtime"][0]["facts"]["available"],
        true
    );
}

#[test]
fn route_and_inherited_resolution_require_visible_pinned_usable_candidates() {
    let data = [fixture("live")];
    for selector in ["route:r", "inherit", "agent:a"] {
        let q = json!({"ref":selector});
        assert!(resolution::parse(&q, &q, Profile::ALL.scoped(false)).is_err());
        let mut p = resolution::parse(&q, &q, Profile::ALL).unwrap();
        p.inputs.keys.insert("agent", vec!["b".into(), "a".into()]);
        assert_eq!(
            resolution::project("owner", &p, &data).unwrap()["ref"],
            "agent:a"
        );
        p.inputs.pins.insert("a".into(), 5);
        assert_eq!(resolution::project("owner", &p, &data), Err("not_found"));
    }
}
#[test]
fn proposal_tombstones_are_absent_on_get_and_removed_on_diff() {
    let mut proposal = Snapshot::default();
    adapters::documents(
        "agent",
        &mut proposal,
        BTreeMap::from([("a".into(), json!({"deleted":true}))]),
    )
    .unwrap();
    let get = plan::parse(json!({"ref":"agent:a","source":"proposal/p"})).unwrap();
    assert_eq!(
        eval::execute("owner", &get, std::slice::from_ref(&proposal)).unwrap(),
        problem("not_found")
    );
    let diff = plan::parse(json!({"kind":"agent","diff":["accepted","proposal/p"]})).unwrap();
    assert_eq!(
        eval::execute("owner", &diff, &[fixture("accepted"), proposal]).unwrap()["items"][0]["change"],
        "removed"
    );
}

#[test]
fn device_observation_reports_cli_capacity_without_revising_declarations() {
    let mut report = json!({"_observed_at_ms":1234,"_capacity":{"max_sessions":9}});
    for field in cowboy::portolan::cards::sections("machine") {
        report[field.key.split_once('.').unwrap().1] = json!(3);
    }
    let mut s = Snapshot::default();
    let mut v = card("machine", "host", "host", "ok", json!({}), vec![]);
    adapters::device(&mut s, &mut v, &report);
    let rev = v["rev"].clone();
    let key = ("machine:host".into(), "capacity".into());
    let field = &s.facets[&key]["max_sessions"];
    assert_eq!(field["effective"], 9);
    assert_eq!(field["declared"], 3);
    assert_eq!(field["observed_at_ms"], 1234);
    report["_capacity"]["max_sessions"] = json!(11);
    adapters::device(&mut s, &mut v, &report);
    assert_eq!(rev, v["rev"]);
    assert_eq!(s.facets[&key]["max_sessions"]["effective"], 11);
}

#[tokio::test]
async fn profile_resolution_is_inside_the_precheck_deadline() {
    struct Slow;
    impl super::super::Host for Slow {
        fn query_profile(&self) -> super::super::BoxFuture<'_, Profile> {
            Box::pin(std::future::pending())
        }
        fn call<'a>(
            &'a self,
            _: &'a str,
            _: Value,
            _: std::time::Duration,
        ) -> super::super::BoxFuture<'a, std::result::Result<Value, String>> {
            panic!("unexpected broker read")
        }
    }
    let result = tokio::time::timeout(
        std::time::Duration::from_secs(1),
        checker::prepare("return matrix.agent.find()", false, &Slow, 5),
    )
    .await
    .unwrap();
    assert_eq!(result, (Profile::OFF, None));
}

#[test]
fn rollout_requires_a_winner_and_verified_kinds_and_masks_link_revisions() {
    use cowboy::portolan::cards::{Release, Winner};
    let mut release = Release {
        winner: None,
        verified: &["session", "machine"],
    };
    assert_eq!(release.profile(), Profile::OFF);
    release.winner = Some(Winner {
        curried: false,
        checker: false,
        strict_null_checks: false,
        deadline_ms: 150,
    });
    let viewer = release.profile().scoped(false);
    assert_eq!(viewer.names().collect::<Vec<_>>(), ["session"]);
    assert!(!permitted(
        &json!({"from":"session","expand":{"machine":{"take":1,"select":["ref"]}}}),
        viewer
    ));
    let mut visible = card(
        "session",
        "s",
        "s",
        "ok",
        json!({}),
        vec!["machine:private".into()],
    );
    let absent = card("session", "s", "s", "ok", json!({}), vec![]);
    scope_links(&mut visible, viewer);
    assert_eq!(visible, absent);
    release.verified = &[];
    assert_eq!(release.profile(), Profile::OFF);
    let disabled = crate::agent_api::HelpExposure {
        query: false,
        ..crate::agent_api::HelpExposure::ALL
    };
    for name in ["query", "cards", "query,cards"] {
        assert!(crate::agent_api::help(name, &disabled).is_none());
    }
    let live = cowboy::portolan::cards::RELEASE;
    let winner = live.winner.expect("frozen winner profile");
    assert!(winner.curried);
    assert!(winner.checker);
    assert!(!winner.strict_null_checks);
    assert_eq!(live.profile(), Profile::ALL);
}

#[test]
fn renamed_diff_keeps_the_nonmatching_version_on_either_side() {
    for sources in [
        json!(["proposal/rename", "live"]),
        json!(["live", "proposal/rename"]),
    ] {
        let plan =
            plan::parse(json!({"kind":"agent","diff":sources,"where":{"name":"Renamed"}})).unwrap();
        let keys =
            indexes::agent_keys(&plan, vec![("a".into(), "Original".into(), false)]).unwrap();
        let mut live = Snapshot::default();
        for id in keys {
            live.insert(card("agent", &id, "Original", "ok", json!({}), vec![]));
        }
        let mut proposal = Snapshot::default();
        adapters::documents(
            "agent",
            &mut proposal,
            BTreeMap::from([("a".into(), json!({"fields":{"name":"Renamed"}}))]),
        )
        .unwrap();
        let sides = if sources[0] == "live" {
            [live, proposal]
        } else {
            [proposal, live]
        };
        let diff = eval::execute("owner", &plan, &sides).unwrap();
        assert_eq!(diff["total"], 1, "{diff}");
        assert_eq!(diff["items"][0]["change"], "changed");
        assert_eq!(
            diff["items"][0]["left"]["name"],
            sides[0].cards["agent:a"]["name"]
        );
        assert_eq!(
            diff["items"][0]["right"]["name"],
            sides[1].cards["agent:a"]["name"]
        );
    }
}

async fn pinned_and_indexed_agents(state: &std::sync::Arc<super::super::AppState>) {
    use crate::store::provider_accounts::{Change, Mutation, agent_use::AgentInitiatedUse};
    let (owner, session) =
        crate::server::agents::tests_support::deny_parent(state, "p4-pinned").await;
    let mut meta = state.hub.session_info(&session).unwrap().meta;
    meta.provider_auth_generation = Some(1);
    meta.provider_behavior = Some(crate::provider::legacy_behavior("codex"));
    let db = state.store.as_ref().unwrap();
    db.insert_session(&meta).await.unwrap();
    let registry = db.provider_accounts(&owner).await.unwrap();
    db.mutate_provider_accounts(
        &owner,
        "cards-allow",
        &Mutation {
            expected_revision: registry.revision,
            change: Change::SetAgentInitiatedUse {
                id: meta.provider_account_id.clone(),
                value: AgentInitiatedUse::Allow,
            },
        },
    )
    .await
    .unwrap();
    let mut definition:crate::store::reader_floor::AgentRevision=serde_json::from_value(json!({
        "runtime":"codex","backend_id":"codex.openai","account_id":meta.provider_account_id,"model":null,"effort":null,
        "override_policy":{},"placement":{},"tools":["tool"],"mcp_bindings":[],"skills":["skill"],"budgets":{},"concurrency":1,"roles":[],"unattended_eligible":false
    })).unwrap();
    let first = db
        .create_agent(&owner, "Original", &definition, None)
        .await
        .unwrap();
    db.bind_session_agent(&owner, &session, &first, 1, "codex")
        .await
        .unwrap();
    let mut second = String::new();
    for i in 1..80 {
        second = db
            .create_agent(&owner, &format!("Agent {i}"), &definition, None)
            .await
            .unwrap();
    }
    db.execute_for_test(&format!(r#"INSERT INTO routes(owner_user_id,id,role,class,schema_version,agent_ids,pinned_revisions) VALUES ('{owner}','pinned','worker','default',1,'["{first}","{second}"]','{{"{first}":1,"{second}":1}}')"#)).await.unwrap();
    definition.model = json!("unsupported");
    db.revise_agent(&owner, &first, 1, "Changed", &definition, false)
        .await
        .unwrap();
    let ledger = super::super::Ledger::for_parent(db.clone(), &state.service_id, &meta).unwrap();
    let reader = |budget| Reader {
        state,
        owner: &owner,
        meta: Some(&meta),
        ledger: Some(&ledger),
        budget_key: &meta.id,
        query_budget: budget,
    };
    let pin_budget = Budget::default();
    let resolved = evaluate_batch(
        &reader(&pin_budget),
        json!({
            "queries":[{"ref":"route:pinned"},{"ref":"inherit"},{"ref":format!("agent:{first}")}],
            "resolve":[{"ref":"route:pinned"},{"ref":"inherit"},null]
        }),
        "pins",
    )
    .await
    .unwrap();
    for i in 0..2 {
        assert_eq!(resolved[i]["ref"], format!("agent:{first}"), "{resolved}");
        assert_eq!(resolved[i]["facts"]["revision"], 1);
        assert_eq!(resolved[i]["facts"]["usable"], true);
    }
    assert_eq!(resolved[2]["facts"]["revision"], 2);
    assert_eq!(resolved[2]["facts"]["usable"], false);
    assert!(
        resolved[2]["facets"]["usage"]["rev"].is_string(),
        "{resolved}"
    );
    assert!(resolved[2]["facets"]["usage"].get("data").is_none());
    for (filter, total) in [
        (json!({}), 80),
        (json!({"state":"ok"}), 79),
        (json!({"summary":"agent blocked"}), 1),
    ] {
        let budget = Budget::default();
        let result = evaluate_batch(
            &Reader {
                state,
                owner: &owner,
                meta: Some(&meta),
                ledger: Some(&ledger),
                budget_key: &meta.id,
                query_budget: &budget,
            },
            json!({"queries":[{"from":"agent","take":1,"where":filter}]}),
            "catalog",
        )
        .await
        .unwrap();
        let page = &result[0];
        assert_eq!(page["total"], total, "{result}");
        assert_eq!(page["items"].as_array().unwrap().len(), 1);
        assert!(budget.used() < 100, "{}", budget.used());
        if total == 80 {
            assert_eq!(page["refine"]["state"], json!([["ok", 79], ["blocked", 1]]));
            assert!(page["next"].is_string());
        }
        if total == 1 {
            assert_eq!(page["items"][0]["rev"], resolved[2]["rev"]);
            assert_eq!(page["items"][0]["ref"], resolved[2]["ref"]);
        }
    }
}

#[tokio::test]
async fn product_catalog_is_independent_private_and_principal_scoped() {
    use crate::prompt_origin::RequestCaller;
    use crate::server::{
        AuthenticatedProductRequest,
        capability_exposure::test_support::{Fixture, OWNER_ID},
    };
    use axum::extract::{Extension, State};
    let fixture = Fixture::new(std::sync::Arc::new(super::super::Bridge)).await;
    let state = &fixture.state;
    *state.query_fixture.write() = Profile::ALL;
    let db = state.store.as_ref().unwrap();
    let mut second = db.user_by_id(OWNER_ID).await.unwrap().unwrap();
    second.id = "123456789abcdef0123456789abcdef0".into();
    second.username = "another".into();
    db.insert_user(&second).await.unwrap();
    let read = |user: &str, caller: RequestCaller, q: Value| {
        let auth = AuthenticatedProductRequest {
            principal: crate::product_auth::ProductPrincipal {
                user_id: user.to_owned(),
                username: "ignored".into(),
                role: crate::admin::AdminRole::Owner,
            },
            caller,
            cookie_session: None,
            device_identity: None,
            permissions: None,
        };
        async move {
            let response =
                catalog_query(State(state.clone()), Extension(auth), q.to_string().into()).await;
            assert_eq!(response.headers()["cache-control"], "private, no-store");
            let status = response.status().as_u16();
            if status == 429 {
                assert!(
                    response.headers()["retry-after"]
                        .to_str()
                        .unwrap()
                        .parse::<u64>()
                        .unwrap()
                        > 0
                )
            }
            let body = axum::body::to_bytes(response.into_body(), 49152)
                .await
                .unwrap();
            (status, serde_json::from_slice::<Value>(&body).unwrap())
        }
    };
    let person = |owner: &str, q: Value| read(owner, RequestCaller::Person, q);
    let domains = json!({"describe":"domains"});
    assert_eq!(
        person(OWNER_ID, domains.clone()).await,
        (200, json!("model"))
    );
    for caller in [RequestCaller::Automation, RequestCaller::agent("absent")] {
        assert_eq!(read(OWNER_ID, caller, domains.clone()).await.0, 404);
    }
    assert_eq!(
        person(OWNER_ID, json!({"from":"account"})).await.1,
        problem("not_found")
    );
    state.hub.set_setting(
        crate::admin::PERMISSIONS_SETTING.into(),
        json!({"default_role":"owner","grants":[]}),
    );
    assert!(state.hub.card_session_index(OWNER_ID).is_empty());
    for k in ["session", "call"] {
        assert_eq!(
            person(OWNER_ID, json!({"from":k})).await.1,
            problem("not_found")
        );
    }
    for k in ["skill", "policy_profile", "mcp_server", "automation"] {
        let (_, page) = person(OWNER_ID, json!({"from":k})).await;
        assert_eq!(page["total"], 0, "{page}");
    }
    db.execute_for_test(&format!("INSERT INTO routes(owner_user_id,id,role,class,schema_version,agent_ids) VALUES ('{OWNER_ID}','private','worker','default',1,'[]'),('{OWNER_ID}','other','worker','default',1,'[]')")).await.unwrap();
    let query = json!({"from":"route","take":1});
    let (_, first) = person(OWNER_ID, query.clone()).await;
    assert_eq!(first["total"], 2, "{first}");
    assert_eq!(person(&second.id, query.clone()).await.1["total"], 0);
    assert_eq!(
        person(&second.id, json!({"ref":"route:private"})).await.1,
        problem("not_found")
    );
    let next = json!({"from":"route","take":1,"cursor":first["next"]});
    assert_eq!(
        person(&second.id, next.clone()).await.1["error"],
        "invalid_cursor"
    );
    assert_ne!(person(OWNER_ID, next).await.1["items"], first["items"]);
    db.set_user_disabled_at(&second.id, Some(2)).await.unwrap();
    assert_eq!(person(&second.id, domains.clone()).await.0, 404);
    for _ in 0..61 {
        if person(OWNER_ID, domains.clone()).await.0 == 429 {
            return;
        }
    }
    panic!("missing per-principal throttle");
}

#[tokio::test]
async fn local_owner_without_product_auth_needs_no_synthetic_user_row() {
    let mut fixture = crate::server::capability_exposure::test_support::Fixture::new(
        std::sync::Arc::new(super::super::Bridge),
    )
    .await;
    *fixture.state.query_fixture.write() = Profile::ALL;
    assert!(current_profile(&fixture.state, "local").await.is_none());
    std::sync::Arc::get_mut(&mut fixture.state)
        .unwrap()
        .product_auth_enabled = false;
    assert_eq!(
        current_profile(&fixture.state, "local").await,
        Some(Profile::ALL)
    );
    assert!(current_profile(&fixture.state, "other").await.is_none());
}
#[test]
fn binding_pages_are_owner_and_observation_scoped() {
    let plan = plan::parse(json!({"ref":"skill:demo","facet":"bindings","take":1})).unwrap();
    let mut s = Snapshot::default();
    let mut row = card(
        "skill",
        "demo",
        "Demo",
        "ok",
        json!({"bindings":17,"revision":2}),
        vec![],
    );
    row["facets"]["bindings"] = json!({"rev":"observation"});
    s.insert(row);
    s.facets.insert(
        ("skill:demo".into(), "bindings".into()),
        json!([{"agent":"agent:first","revision":1}]),
    );
    let first = eval::execute("one", &plan, &[s]).unwrap();
    assert_eq!(first["data"][0]["revision"], 1);
    let next =
        plan::parse(json!({"ref":"skill:demo","facet":"bindings","take":1,"cursor":first["next"]}))
            .unwrap();
    assert_eq!(eval::binding_offset(&next, "one", "observation"), Ok(1));
    assert!(eval::binding_offset(&next, "two", "observation").is_err());
    assert!(eval::binding_offset(&next, "one", "changed").is_err());
}

#[tokio::test]
async fn resource_budget_precedes_payload_and_relationship_pages_include_retained_pins() {
    use crate::server::capability_exposure::test_support::{Fixture, OWNER_ID};
    use crate::store::policy_profiles::{EffectivePolicy, registry::Resource};
    let fixture = Fixture::new(std::sync::Arc::new(super::super::Bridge)).await;
    let state = &fixture.state;
    *state.query_fixture.write() = Profile::ALL;
    state.hub.set_setting(
        crate::admin::PERMISSIONS_SETTING.into(),
        json!({"default_role":"owner","grants":[]}),
    );
    let db = state.store.as_ref().unwrap();
    let profile = Resource::Profile(EffectivePolicy::default());
    let (id, _) = db
        .append_resource_revision(OWNER_ID, &profile, None, false)
        .await
        .unwrap();
    let definition=serde_json::from_value(json!({
        "runtime":"codex","backend_id":"codex.openai","account_id":"default","model":null,"effort":null,
        "override_policy":{},"placement":{},"tools":[],"mcp_bindings":[],"skills":[],"budgets":{},"concurrency":1,"roles":[],"unattended_eligible":false
    })).unwrap();
    for i in 0..19 {
        let agent = db
            .create_agent(OWNER_ID, &format!("Agent {i}"), &definition, None)
            .await
            .unwrap();
        db.execute_for_test(&format!("INSERT INTO agent_policy_profiles(owner_user_id,agent_id,agent_revision,resource_id,resource_revision) VALUES ('{OWNER_ID}','{agent}',1,'{id}',1)")).await.unwrap();
    }
    db.append_resource_revision(OWNER_ID, &profile, Some((&id, 1)), false)
        .await
        .unwrap();
    let budget = Budget::default();
    let reader = Reader {
        state,
        owner: OWNER_ID,
        meta: None,
        ledger: None,
        budget_key: "resource-pages",
        query_budget: &budget,
    };
    let key = format!("policy_profile:{id}");
    let results = evaluate_batch(
        &reader,
        json!({"queries":[{"ref":key},{"ref":key,"facet":"bindings","take":16}]}),
        "owner",
    )
    .await
    .unwrap();
    assert_eq!(results[0]["facts"]["revision"], 2, "{results}");
    assert_eq!(results[0]["facts"]["bindings"], 19);
    assert_eq!(results[0]["links"].as_array().unwrap().len(), 16);
    let page = evaluate_batch(
        &reader,
        json!({"queries":[{"ref":key,"facet":"bindings","take":16,"cursor":results[1]["next"]}]}),
        "owner",
    )
    .await
    .unwrap();
    assert_eq!(page[0]["data"].as_array().unwrap().len(), 3, "{page}");
    assert_eq!(page[0]["data"][0]["revision"], 1);
    assert_eq!(page[0]["view_rev"], results[0]["view_rev"]);
    let other = db
        .create_agent(OWNER_ID, "Replacement", &definition, None)
        .await
        .unwrap();
    db.execute_for_test(&format!("UPDATE agent_policy_profiles SET agent_id='{other}' WHERE resource_id='{id}' AND agent_id=(SELECT MIN(agent_id) FROM agent_policy_profiles WHERE resource_id='{id}')")).await.unwrap();
    // Use a fresh rate window to isolate cursor validation from the
    // independent per-principal repeated-page budget.
    let budget = Budget::default();
    let reader = Reader {
        query_budget: &budget,
        ..reader
    };
    let changed = evaluate_batch(
        &reader,
        json!({"queries":[{"ref":key,"facet":"bindings","take":16,"cursor":results[1]["next"]}]}),
        "owner",
    )
    .await
    .unwrap();
    assert_eq!(changed[0]["error"], "invalid_cursor", "{changed}");
    db.execute_for_test(&format!(
        "UPDATE policy_profiles SET payload='broken' WHERE id='{id}' AND revision=2"
    ))
    .await
    .unwrap();
    let mut p = plan::parse(json!({"ref":key})).unwrap();
    p.pin(&reader).await.unwrap();
    assert_eq!(p.cost.nodes, 17);
    assert!(run(&reader, "owner", &p, Profile::ALL).await.is_err());
}

#[tokio::test]
async fn p10c_card_facets_enforce_redaction_visibility_budget_and_ui_mcp_parity() {
    use super::super::{Bridge, Grant, Host, Ledger};
    use crate::store::admission_ledger::{
        NewP10Reservation, P10HardKind, P10ReservationKey, P10ReservationTransition,
    };
    use crate::store::p10_management::{
        P10AccountGrantLimits, P10AccountGrantScope, P10GranteeGrantView, P10ProfileKind,
        PutP10ManagementProfile,
    };
    use crate::store::supply::{Card as SupplyCard, Pin as SupplyPin, Protocol, Task};
    use crate::{core::Hub, server::capability_exposure::test_support::Fixture};
    use std::{sync::Arc, time::Duration};

    // 1. Redaction helper rejects raw IPv4/IPv6 literals and secret patterns.
    assert!(adapters::p10_facets::is_redacted_token("ovh-prod"));
    assert!(!adapters::p10_facets::is_redacted_token("192.0.2.15"));
    assert!(!adapters::p10_facets::is_redacted_token("2001:db8::1"));
    assert!(!adapters::p10_facets::is_redacted_token("Bearer secret"));
    assert!(!adapters::p10_facets::is_redacted_token("host-10.0.0.1"));

    // 2. Unauthorized supply is filtered BEFORE listing/counting/searching/caching.
    let make_offering = |id: &str| {
        (
            SupplyPin {
                id: id.into(),
                revision: 1,
            },
            SupplyCard::Offering {
                provider: SupplyPin {
                    id: "prv-1".into(),
                    revision: 1,
                },
                model: SupplyPin {
                    id: "mdl-1".into(),
                    revision: 1,
                },
                remote_id: "gpt-test".into(),
                endpoint: "https://api.example.org".into(),
                protocol: Protocol::OpenaiChat,
                pricing_revision: 1,
                context_window: 128_000,
                data_policy: "zdr".into(),
                capabilities: Default::default(),
                task: Task::Agentic,
                serving_hosts: vec![],
            },
        )
    };
    let all_supply = vec![make_offering("off-allowed"), make_offering("off-hidden")];
    let grantee_grant = P10GranteeGrantView {
        grant_id: "grt-1".into(),
        account_id: "acct-1".into(),
        entitlement_id: "ent-1".into(),
        credential_schema: "ordinary-api-key-v1".into(),
        allowed_tasks: vec!["agentic".into()],
        allowed_agents: vec!["agent-1".into()],
        allowed_offerings: vec!["off-allowed".into()],
        scope: P10AccountGrantScope::default(),
        limits: P10AccountGrantLimits::default(),
        expires_at_ms: 9_999_999_999_999,
        revision: 1,
    };
    let filtered = adapters::p10_facets::filter_authorized_supply(
        all_supply.clone(),
        false,
        std::slice::from_ref(&grantee_grant),
    );
    assert_eq!(filtered.len(), 1);
    assert_eq!(filtered[0].0.id, "off-allowed");
    assert!(adapters::p10_facets::filter_authorized_supply(all_supply, false, &[]).is_empty());

    // 3. Eligibility states (#9, R2 #3, R2 #4):
    //    - empty call_policy.offerings = DENY (never wildcard allow)
    //    - missing/corrupt bound call_policy or ambiguous multi-agent offering = UNRESOLVED
    //    - active freezes apply to grantees without owner metrics
    //    - unrelated freeze scopes and past-window/unrelated-pool exhaustion do NOT falsely block
    use adapters::p10_facets::{CallPolicyGate, resolve_call_policy_gate};
    let unresolved = adapters::p10_facets::evaluate_eligibility_facet(
        "offering",
        "off-allowed",
        "ok",
        Some(Task::Agentic),
        true,
        &[],
        CallPolicyGate::Unbound,
        &[],
        None,
        &[],
        &[],
        &[],
    );
    assert_eq!(unresolved["state"], "unresolved");
    assert_eq!(unresolved["selectable"], false);

    let eligible = adapters::p10_facets::evaluate_eligibility_facet(
        "offering",
        "off-allowed",
        "ok",
        Some(Task::Agentic),
        true,
        &[],
        CallPolicyGate::Unbound,
        &[],
        None,
        &["hawk".into()],
        &[],
        &[],
    );
    assert_eq!(eligible["state"], "eligible");
    assert_eq!(eligible["selectable"], true);

    // Empty call_policy.offerings must DENY (matching AdmissionEvaluator).
    let empty_offerings_policy = crate::store::p10_management::P10ManagementProfileRecord {
        owner_user_id: "owner-1".into(),
        kind: P10ProfileKind::CallPolicy,
        slug: "deny-all".into(),
        revision: 1,
        payload_json: json!({
            "classes": ["interactive"],
            "targets": ["codex"],
            "tiers": ["routine"],
            "risks": ["routine"],
            "efforts": ["medium"],
            "lineages": ["openai"],
            "offerings": [],
            "max_depth": 1,
            "design_rounds": 1,
            "implementation_rounds": 1,
            "defer_above_used_percent": 80,
            "remaining_floor_percent": 20,
            "max_age_seconds": 300
        })
        .to_string(),
        dependencies: vec![],
        payload_digest: "a".repeat(64),
        archived: false,
        actor_id: "person:owner-1".into(),
        created_at_ms: 1_000,
        operation_id: "op-empty-off".into(),
    };
    let allow_offerings_policy = crate::store::p10_management::P10ManagementProfileRecord {
        payload_json: json!({
            "classes": ["interactive"],
            "targets": ["codex"],
            "tiers": ["routine"],
            "risks": ["routine"],
            "efforts": ["medium"],
            "lineages": ["openai"],
            "offerings": ["off-allowed"],
            "max_depth": 1,
            "design_rounds": 1,
            "implementation_rounds": 1,
            "defer_above_used_percent": 80,
            "remaining_floor_percent": 20,
            "max_age_seconds": 300
        })
        .to_string(),
        slug: "allow-one".into(),
        ..empty_offerings_policy.clone()
    };
    let mk_binding =
        |agent_id: &str,
         slug: &str,
         profile: Option<crate::store::p10_management::P10ManagementProfileRecord>| {
            crate::store::p10_management::P10CurrentTargetBinding {
                binding: crate::store::p10_management::P10ProfileBindingRecord {
                    owner_user_id: "owner-1".into(),
                    target_kind: crate::store::p10_management::P10BindingTargetKind::Agent,
                    target_id: agent_id.into(),
                    target_revision: 1,
                    profile_kind: P10ProfileKind::CallPolicy,
                    profile_slug: slug.into(),
                    profile_revision: 1,
                    payload_digest: "a".repeat(64),
                    created_at_ms: 1_000,
                },
                profile,
                head_archived: false,
            }
        };
    let deny_gate = resolve_call_policy_gate(
        "offering",
        "off-allowed",
        Some(1),
        &["agent:ag-deny".into()],
        &[mk_binding(
            "ag-deny",
            "deny-all",
            Some(empty_offerings_policy.clone()),
        )],
    );
    assert_eq!(deny_gate, CallPolicyGate::Denied { revision: 1 });
    let denied_empty_policy = adapters::p10_facets::evaluate_eligibility_facet(
        "offering",
        "off-allowed",
        "ok",
        Some(Task::Agentic),
        true,
        &[],
        deny_gate,
        &[],
        None,
        &["hawk".into()],
        &[],
        &[],
    );
    assert_eq!(denied_empty_policy["state"], "blocked");
    assert_eq!(denied_empty_policy["selectable"], false);
    assert!(
        denied_empty_policy["unmet_gates"]
            .as_array()
            .unwrap()
            .iter()
            .any(|g| g == "call_policy")
    );

    // R2 #3: Missing bound profile -> `Unresolved` (NEVER skipped to eligible!).
    let missing_gate = resolve_call_policy_gate(
        "offering",
        "off-allowed",
        Some(1),
        &["agent:ag-broken".into()],
        &[mk_binding("ag-broken", "missing-slug", None)],
    );
    assert_eq!(missing_gate, CallPolicyGate::Unresolved);
    let unresolved_missing = adapters::p10_facets::evaluate_eligibility_facet(
        "offering",
        "off-allowed",
        "ok",
        Some(Task::Agentic),
        true,
        &[],
        missing_gate,
        &[],
        None,
        &["hawk".into()],
        &[],
        &[],
    );
    assert_eq!(unresolved_missing["state"], "unresolved");
    assert_eq!(unresolved_missing["selectable"], false);

    // R2 #3: Offering linked to 2 Agents whose current bindings disagree -> `Unresolved`!
    let ambiguous_gate = resolve_call_policy_gate(
        "offering",
        "off-allowed",
        Some(1),
        &["agent:ag-allow".into(), "agent:ag-deny".into()],
        &[
            mk_binding("ag-allow", "allow-one", Some(allow_offerings_policy)),
            mk_binding("ag-deny", "deny-all", Some(empty_offerings_policy)),
        ],
    );
    assert_eq!(ambiguous_gate, CallPolicyGate::Unresolved);
    let unresolved_ambig = adapters::p10_facets::evaluate_eligibility_facet(
        "offering",
        "off-allowed",
        "ok",
        Some(Task::Agentic),
        true,
        &[],
        ambiguous_gate,
        &[],
        None,
        &["hawk".into()],
        &[],
        &[],
    );
    assert_eq!(unresolved_ambig["state"], "unresolved");
    assert_eq!(unresolved_ambig["selectable"], false);

    // Unrelated freeze scope + past-window / unrelated-pool exhaustion do NOT block `off-allowed`.
    let unrelated_metrics = crate::store::p10_management::P10OwnerAdmissionMetrics {
        owner_user_id: "owner-1".into(),
        pools: vec![
            crate::store::p10_management::P10BudgetPoolSummary {
                pool: "pool-other-provider".into(),
                window_id: "2026-12-15".into(),
                kind: "usd_micros".into(),
                limit_amount: 10_000,
                settled_amount: 10_000,
                reserved_amount: 0,
                unknown_amount: 0,
                remaining_amount: 0,
                is_current_window: true,
            },
            crate::store::p10_management::P10BudgetPoolSummary {
                pool: "global".into(),
                window_id: "2026-12-14".into(),
                kind: "usd_micros".into(),
                limit_amount: 10_000,
                settled_amount: 10_000,
                reserved_amount: 0,
                unknown_amount: 0,
                remaining_amount: 0,
                is_current_window: false,
            },
        ],
        total_settled_usd_micros: 20_000,
        total_reserved_usd_micros: 0,
        total_unknown_usd_micros: 0,
        total_remaining_usd_micros: Some(0),
        tightest_remaining_usd_micros: Some(0),
        admitted_count: 1,
        denied_count: 0,
        deferred_count: 0,
        active_freezes: 1,
        active_freeze_scopes: vec![("other-scope".into(), "image".into())],
        live_cutover_enabled: false,
    };
    let still_eligible = adapters::p10_facets::evaluate_eligibility_facet(
        "offering",
        "off-allowed",
        "ok",
        Some(Task::Agentic),
        true,
        &[],
        CallPolicyGate::Unbound,
        &unrelated_metrics.active_freeze_scopes,
        Some(&unrelated_metrics),
        &["hawk".into()],
        &[],
        &[],
    );
    assert_eq!(still_eligible["state"], "eligible");
    assert_eq!(still_eligible["selectable"], true);

    let blocked_tool = adapters::p10_facets::evaluate_eligibility_facet(
        "offering",
        "off-hidden",
        "ok",
        Some(Task::Embed),
        false,
        &[grantee_grant],
        CallPolicyGate::Unbound,
        &[],
        None,
        &["hawk".into()],
        &[],
        &[],
    );
    assert_eq!(blocked_tool["state"], "blocked");
    assert_eq!(blocked_tool["selectable"], false);
    assert_eq!(blocked_tool["tool_only"], true);
    assert!(
        blocked_tool["unmet_gates"]
            .as_array()
            .unwrap()
            .iter()
            .any(|g| g == "principal_grant")
    );

    // 4. End-to-end UI (`catalog_query`) and MCP (`query.batch`) redacted parity on
    //    bound `placement` (resolved via `p10_profile_bindings`, not alphabetical) and
    //    `budget` facets, within 8192-byte bound, no raw IPs, no double counting.
    let f = Fixture::with_hub_url(Arc::new(Bridge), Hub::new(), "p10c-cards", None, None).await;
    let meta = f.add("p10c-parent", "codex", false).await;
    let state = &f.state;
    *state.query_fixture.write() = Profile::ALL;
    state.hub.set_setting(
        crate::admin::PERMISSIONS_SETTING.into(),
        json!({"default_role":"operator","grants":[{"account":"owner","role":"owner"}]}),
    );
    let store = state.store.as_ref().unwrap();
    let owner = meta.owner_user_id.as_deref().unwrap();
    store
        .execute_for_test(&format!(
            "UPDATE users SET username='owner' WHERE id='{owner}'"
        ))
        .await
        .unwrap();

    // Seed an Agent rev 1 and bind `site-policy` (while an alphabetically earlier `aaa-other` profile exists!).
    let acct_id = "11111111-1111-4111-8111-111111111111";
    for stmt in [
        format!(
            r#"INSERT INTO provider_account_registries VALUES ('{owner}',1,'{{"revision":1,"accounts":[{{"id":"{acct_id}","provider_id":"matrix-pi","label":"OpenRouter","enabled":true}}],"defaults":{{}}}}')"#
        ),
        format!(
            "INSERT INTO account_metadata VALUES ('{owner}','{acct_id}','openrouter','api_key','ordinary-api-key-v1','portable','ready',1,'matrix-pi',NULL,'allow')"
        ),
        format!(
            "INSERT INTO identities VALUES ('{owner}','idn-card-1','openrouter',NULL,'OpenRouter','{acct_id}',1)"
        ),
        format!(
            "INSERT INTO entitlements VALUES ('{owner}','ent-card-1','idn-card-1','openrouter','api_key','{acct_id}',1)"
        ),
        format!("INSERT INTO provider_accounts VALUES ('{owner}','{acct_id}','ent-card-1')"),
        format!(
            "INSERT INTO agents(owner_user_id,id,name,archived,current_revision,generation_key) VALUES ('{owner}','ag-bound','Bound Agent',FALSE,1,NULL)"
        ),
        format!(
            r#"INSERT INTO agent_revisions VALUES ('{owner}','ag-bound',1,1,'{{"runtime":"codex","backend_id":"codex.openai","account_id":"{acct_id}","model":null,"effort":null,"override_policy":{{}},"placement":{{}},"tools":[],"mcp_bindings":[],"skills":[],"budgets":{{}},"concurrency":1,"roles":["review"],"unattended_eligible":true}}')"#
        ),
    ] {
        store.execute_for_test(&stmt).await.unwrap();
    }

    let decoy_payload = r#"{"runtime":{"required":["decoy-site"],"preferred":[],"resources":{"cpu_millis":1000,"memory_mib":512,"slots":1}},"execution":{"required":["decoy-site"],"preferred":[],"resources":{"cpu_millis":1000,"memory_mib":512,"slots":1}},"descendants":{"runtime":{"required":null,"preferred":[],"resources":{"cpu_millis":0,"memory_mib":0,"slots":0}},"execution":{"required":null,"preferred":[],"resources":{"cpu_millis":0,"memory_mib":0,"slots":0}}}}"#;
    let decoy_digest =
        crate::store::p10_management::compute_profile_payload_digest(decoy_payload, &[]).unwrap();
    store
        .p10_put_management_profile(
            &PutP10ManagementProfile {
                owner_user_id: owner.into(),
                kind: P10ProfileKind::PlacementProfile,
                slug: "aaa-decoy".into(),
                expected_revision: 0,
                payload_json: decoy_payload.into(),
                dependencies: vec![],
                payload_digest: decoy_digest,
                archived: false,
                actor_id: format!("person:{owner}"),
                operation_id: "op-card-decoy-1".into(),
                agent_session: None,
                portolan_base: None,
                portolan_digest: None,
                privileged: false,
                now_ms: 999,
            },
            None,
        )
        .await
        .unwrap();

    let placement_payload = r#"{"runtime":{"required":["ovh","192.0.2.9"],"preferred":[{"enrollment":"ovh","weight":90},{"enrollment":"2001:db8::9","weight":50}],"resources":{"cpu_millis":1000,"memory_mib":512,"slots":1}},"execution":{"required":["hawk"],"preferred":[],"resources":{"cpu_millis":1000,"memory_mib":512,"slots":1}},"descendants":{"runtime":{"required":null,"preferred":[],"resources":{"cpu_millis":0,"memory_mib":0,"slots":0}},"execution":{"required":null,"preferred":[],"resources":{"cpu_millis":0,"memory_mib":0,"slots":0}}}}"#;
    let placement_digest =
        crate::store::p10_management::compute_profile_payload_digest(placement_payload, &[])
            .unwrap();
    store
        .p10_put_management_profile(
            &PutP10ManagementProfile {
                owner_user_id: owner.into(),
                kind: P10ProfileKind::PlacementProfile,
                slug: "site-policy".into(),
                expected_revision: 0,
                payload_json: placement_payload.into(),
                dependencies: vec![],
                payload_digest: placement_digest.clone(),
                archived: false,
                actor_id: format!("person:{owner}"),
                operation_id: "op-card-place-1".into(),
                agent_session: None,
                portolan_base: None,
                portolan_digest: None,
                privileged: false,
                now_ms: 1_000,
            },
            None,
        )
        .await
        .unwrap();
    store
        .execute_for_test(&format!(
            "INSERT INTO p10_profile_bindings \
             (owner_user_id,target_kind,target_id,target_revision,\
              profile_kind,profile_slug,profile_revision,payload_digest,created_at_ms) \
             VALUES ('{owner}','agent','ag-bound',1,'placement_profile','site-policy',1,'{placement_digest}',1001)"
        ))
        .await
        .unwrap();

    let today_win = chrono::Utc::now().format("%Y-%m-%d").to_string();
    store
        .p10_hold_bound(
            &["global"],
            &["launch"],
            &NewP10Reservation {
                owner_user_id: owner.into(),
                operation_id: "op-card-b1".into(),
                effect_id: "eff-card-b1".into(),
                pool: "pool-main".into(),
                window_id: today_win.clone(),
                kind: P10HardKind::UsdMicros,
                intent_digest: "e".repeat(64),
                policy_revision: 1,
                pricing_revision: 1,
                lease_epoch: 1,
                limit_amount: 40_000,
                bound_amount: Some(15_000),
                admission_id: None,
                now_ms: 1_000,
            },
        )
        .await
        .unwrap();
    let card_res_key = P10ReservationKey {
        owner_user_id: owner.into(),
        operation_id: "op-card-b1".into(),
        effect_id: "eff-card-b1".into(),
        pool: "pool-main".into(),
        window_id: today_win,
        kind: P10HardKind::UsdMicros,
    };
    store
        .p10_transition_reservation(
            &card_res_key,
            &P10ReservationTransition::MarkDispatched,
            1_001,
        )
        .await
        .unwrap();
    store
        .p10_transition_reservation(
            &card_res_key,
            &P10ReservationTransition::SettleFinal {
                charged_amount: 10_000,
                receipt_ref: "rcpt-card-1".into(),
            },
            1_002,
        )
        .await
        .unwrap();

    let grant = Grant {
        grant_id: "grant-p10c".into(),
        parent_session_id: meta.id.clone(),
        agent_api: true,
        agent_actions: false,
        mcp: false,
    };
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let connection = state
        .machine_control
        .install("hawk".into(), "epoch".into(), true, 70, tx);
    let ledger = Ledger::for_parent(store.clone(), &state.service_id, &meta).unwrap();
    let host = SessionHost {
        state,
        connection: &connection,
        grant: &grant,
        meta: &meta,
        ledger: &ledger,
        query_budget: Default::default(),
        exposure: crate::agent_api::HelpExposure::ALL,
        observed_ops: Default::default(),
        observed_skills: Default::default(),
        observed_help_topic: Default::default(),
        observed_paginated: Default::default(),
        reserved_relays: Default::default(),
        unresolved_notice_settlements: Default::default(),
    };
    let budget_q = json!({"ref": "service:controller", "facet": "budget"});
    let mcp_res = host
        .call(
            "query.batch",
            json!({"queries": [budget_q.clone(), {"ref": "agent:ag-bound", "facet": "placement"}]}),
            Duration::from_secs(10),
        )
        .await
        .unwrap();
    assert_eq!(mcp_res[0]["data"]["settled"], 10_000, "{mcp_res}");
    assert_eq!(mcp_res[0]["data"]["reserved"], 0);
    assert_eq!(mcp_res[0]["data"]["unknown"], 0);
    assert_eq!(mcp_res[0]["data"]["remaining"], 30_000);
    assert!(mcp_res[0].to_string().len() <= 8192);

    // Placement facet on `agent:ag-bound` resolves its bound `site-policy` (NOT `aaa-decoy`!)
    // and strips raw IPv4 and IPv6 literals!
    let placement_str = mcp_res[1].to_string();
    assert!(placement_str.contains("site-policy"), "{placement_str}");
    assert!(!placement_str.contains("decoy-site"), "{placement_str}");
    assert!(placement_str.contains("ovh"), "{placement_str}");
    assert!(!placement_str.contains("192.0.2.9"), "{placement_str}");
    assert!(!placement_str.contains("2001:db8::9"), "{placement_str}");
    assert!(placement_str.len() <= 8192);

    // UI `catalog_query` returns exact parity with MCP `query.batch`.
    let auth = crate::server::AuthenticatedProductRequest {
        principal: crate::product_auth::ProductPrincipal {
            user_id: owner.into(),
            username: "owner".into(),
            role: crate::admin::AdminRole::Owner,
        },
        caller: crate::prompt_origin::RequestCaller::Person,
        cookie_session: None,
        device_identity: None,
        permissions: None,
    };
    let ui_resp = catalog_query(
        axum::extract::State(state.clone()),
        axum::extract::Extension(auth.clone()),
        budget_q.to_string().into(),
    )
    .await;
    assert_eq!(ui_resp.status(), axum::http::StatusCode::OK);
    let ui_bytes = axum::body::to_bytes(ui_resp.into_body(), 8192)
        .await
        .unwrap();
    let ui_json: Value = serde_json::from_slice(&ui_bytes).unwrap();
    assert_eq!(ui_json["data"], mcp_res[0]["data"]);

    // 5. End-to-end non-owner grantee Offering visibility & eligibility (#10):
    //    Seed owner's two offerings (`off-granted` and `off-secret`), create non-owner
    //    `member-bob`, verify hidden without grant, then grant ONLY `off-granted` and
    //    verify `member-bob` sees ONLY `off-granted` (redacted) AND reaches `eligible`!
    let now_ms = chrono::Utc::now().timestamp_millis();
    let bob_id = "b".repeat(32);
    store
        .insert_user(&crate::store::ProductUser {
            id: bob_id.clone(),
            username: "member-bob".into(),
            password_algo: "fixture".into(),
            password_hash: "unused".into(),
            created_at_ms: now_ms,
            updated_at_ms: now_ms,
            disabled_at_ms: None,
        })
        .await
        .unwrap();
    let digest = "a".repeat(64);
    let prv_payload = json!({
        "kind": "provider",
        "provider_key": "openrouter",
        "descriptor_digest": digest,
        "label": "OpenRouter",
        "endpoint": "https://openrouter.ai/api/v1"
    })
    .to_string();
    let mdl_payload = json!({
        "kind": "model",
        "canonical_id": "openai/gpt-4o",
        "maker": "openai",
        "lineage": "exact"
    })
    .to_string();
    let off_payload = |remote: &str| {
        json!({
            "kind": "offering",
            "provider": {"id": "prv-1", "revision": 1},
            "model": {"id": "mdl-1", "revision": 1},
            "remote_id": remote,
            "endpoint": "https://secret-internal.example/v1",
            "protocol": "openai_chat",
            "pricing_revision": 1,
            "context_window": 128000,
            "data_policy": "zdr",
            "capabilities": {},
            "task": "agentic",
            "serving_hosts": []
        })
        .to_string()
    };
    for stmt in [
        format!(
            "INSERT INTO providers VALUES ('{owner}','prv-1',1,'openrouter','{digest}','{prv_payload}')"
        ),
        format!("INSERT INTO models VALUES ('{owner}','mdl-1',1,'{mdl_payload}')"),
        format!(
            "INSERT INTO offerings VALUES ('{owner}','off-granted',1,'prv-1',1,'mdl-1',1,'{}')",
            off_payload("gpt-granted")
        ),
        format!(
            "INSERT INTO offerings VALUES ('{owner}','off-secret',1,'prv-1',1,'mdl-1',1,'{}')",
            off_payload("gpt-secret")
        ),
    ] {
        store.execute_for_test(&stmt).await.unwrap();
    }

    let bob_auth = crate::server::AuthenticatedProductRequest {
        principal: crate::product_auth::ProductPrincipal {
            user_id: bob_id.clone(),
            username: "member-bob".into(),
            role: crate::admin::AdminRole::Operator,
        },
        caller: crate::prompt_origin::RequestCaller::Person,
        cookie_session: None,
        device_identity: None,
        permissions: None,
    };
    // Without active grant, non-owner cannot see `offering` kind.
    let no_grant_resp = catalog_query(
        axum::extract::State(state.clone()),
        axum::extract::Extension(bob_auth.clone()),
        json!({"from": "offering"}).to_string().into(),
    )
    .await;
    let no_grant_bytes = axum::body::to_bytes(no_grant_resp.into_body(), 8192)
        .await
        .unwrap();
    let no_grant_json: Value = serde_json::from_slice(&no_grant_bytes).unwrap();
    assert_eq!(no_grant_json["error"], "not_found", "{no_grant_json}");

    // Issue active non-revoked non-expired Account Grant for ONLY `off-granted`.
    store
        .p10_issue_account_grant(&crate::store::p10_management::NewP10AccountGrant {
            owner_user_id: owner.into(),
            grant_id: Some("grt-bob-1".into()),
            grantee_principal: bob_id,
            account_id: acct_id.into(),
            credential_id: "cred-secret-owner".into(),
            entitlement_id: "ent-card-1".into(),
            credential_schema: "ordinary-api-key-v1".into(),
            allowed_tasks: vec!["agentic".into()],
            allowed_agents: vec!["ag-bound".into()],
            allowed_offerings: vec!["off-granted".into()],
            scope: P10AccountGrantScope {
                runtime: Some("pi".into()),
                provider: Some("openrouter".into()),
                credential_realm: Some("ordinary".into()),
                workspace_ids: vec![],
                allow_agent_initiated: false,
            },
            limits: P10AccountGrantLimits::default(),
            expires_at_ms: now_ms + 3_600_000,
            now_ms,
        })
        .await
        .unwrap();

    // Enroll & connect the `ovh` machine runtime so live freshness resolves.
    let key_dir = tempfile::tempdir().unwrap();
    let machine_key = crate::machine_auth::MachineIdentity::load_or_create(key_dir.path())
        .unwrap()
        .public_key()
        .to_owned();
    store
        .execute_for_test(&format!(
            "UPDATE machines SET public_key='{machine_key}', status='online' WHERE id='ovh'"
        ))
        .await
        .unwrap();
    let runtime = crate::remote_runtime::RemoteRuntime::for_test(state.hub.clone(), vec![]);
    runtime.connect_for_test();
    state.runtime_router.install("ovh".into(), runtime);
    state.machine_snapshots.publish().await;

    // Non-owner queries `from: "offering"` -> sees ONLY `off-granted`, zero `off-secret` / secrets / provider IDs!
    let list_resp = catalog_query(
        axum::extract::State(state.clone()),
        axum::extract::Extension(bob_auth.clone()),
        json!({"from": "offering"}).to_string().into(),
    )
    .await;
    assert_eq!(list_resp.status(), axum::http::StatusCode::OK);
    let list_bytes = axum::body::to_bytes(list_resp.into_body(), 8192)
        .await
        .unwrap();
    let list_text = String::from_utf8(list_bytes.to_vec()).unwrap();
    let list_json: Value = serde_json::from_str(&list_text).unwrap();
    let items = list_json["items"].as_array().unwrap();
    assert_eq!(items.len(), 1, "{list_json}");
    assert_eq!(items[0]["ref"], "offering:off-granted");
    assert!(!list_text.contains("off-secret"));
    assert!(!list_text.contains("cred-secret-owner"));
    assert!(!list_text.contains("prv-1"));
    assert!(!list_text.contains("secret-internal.example"));

    // Non-owner queries eligibility facet on `offering:off-granted` -> reaches `eligible` & `selectable: true`!
    let elig_resp = catalog_query(
        axum::extract::State(state.clone()),
        axum::extract::Extension(bob_auth.clone()),
        json!({"ref": "offering:off-granted", "facet": "eligibility"})
            .to_string()
            .into(),
    )
    .await;
    assert_eq!(elig_resp.status(), axum::http::StatusCode::OK);
    let elig_bytes = axum::body::to_bytes(elig_resp.into_body(), 8192)
        .await
        .unwrap();
    let elig_json: Value = serde_json::from_slice(&elig_bytes).unwrap();
    assert_eq!(elig_json["data"]["state"], "eligible", "{elig_json}");
    assert_eq!(elig_json["data"]["selectable"], true);

    // R2 #6: Even if a cross-provider Offering (`off-anth`, provider `anthropic`) is forcibly
    // inserted into an OpenRouter grant's `allowed_offerings_json`, `pin_grantee_offerings`
    // MUST refuse to project it!
    let digest_an = "b".repeat(64);
    let prv_an_payload = json!({
        "kind": "provider",
        "provider_key": "anthropic",
        "descriptor_digest": digest_an,
        "label": "Anthropic",
        "endpoint": "https://api.anthropic.com"
    })
    .to_string();
    let off_anth_payload = json!({
        "kind": "offering",
        "provider": {"id": "prv-an", "revision": 1},
        "model": {"id": "mdl-1", "revision": 1},
        "remote_id": "claude-opus",
        "endpoint": "https://api.anthropic.com/v1",
        "protocol": "anthropic_messages",
        "pricing_revision": 1,
        "context_window": 200_000,
        "data_policy": "zdr",
        "capabilities": {},
        "task": "agentic",
        "serving_hosts": []
    })
    .to_string();
    for stmt in [
        format!(
            "INSERT INTO providers VALUES ('{owner}','prv-an',1,'anthropic','{digest_an}','{prv_an_payload}')"
        ),
        format!(
            "INSERT INTO offerings VALUES ('{owner}','off-anth',1,'prv-an',1,'mdl-1',1,'{off_anth_payload}')"
        ),
        format!(
            r#"UPDATE p10_account_grants SET allowed_offerings_json='["off-granted","off-anth"]' WHERE owner_user_id='{owner}' AND grant_id='grt-bob-1'"#
        ),
    ] {
        store.execute_for_test(&stmt).await.unwrap();
    }
    let filtered_resp = catalog_query(
        axum::extract::State(state.clone()),
        axum::extract::Extension(bob_auth.clone()),
        json!({"from": "offering"}).to_string().into(),
    )
    .await;
    assert_eq!(filtered_resp.status(), axum::http::StatusCode::OK);
    let filtered_text = String::from_utf8(
        axum::body::to_bytes(filtered_resp.into_body(), 8192)
            .await
            .unwrap()
            .to_vec(),
    )
    .unwrap();
    let filtered_json: Value = serde_json::from_str(&filtered_text).unwrap();
    assert_eq!(
        filtered_json["items"].as_array().unwrap().len(),
        1,
        "{filtered_json}"
    );
    assert_eq!(filtered_json["items"][0]["ref"], "offering:off-granted");
    assert!(!filtered_text.contains("off-anth"));

    // R3 #2: Active `provider:prv-1` freeze MUST block non-owner grantee eligibility
    // server-side even though Card display links are redacted (zero `prv-1` leakage!).
    store
        .p10_freeze_admission(&crate::store::admission_ledger::P10FreezeRequest {
            scope: "provider:prv-1".into(),
            capability: "launch".into(),
            reason: "r3-provider-freeze".into(),
            in_flight_drained: false,
            min_reader_schema: 1,
            now_ms: now_ms + 5,
        })
        .await
        .unwrap();
    let prv_frozen_resp = catalog_query(
        axum::extract::State(state.clone()),
        axum::extract::Extension(bob_auth.clone()),
        json!({"ref": "offering:off-granted", "facet": "eligibility"})
            .to_string()
            .into(),
    )
    .await;
    assert_eq!(prv_frozen_resp.status(), axum::http::StatusCode::OK);
    let prv_frozen_text = String::from_utf8(
        axum::body::to_bytes(prv_frozen_resp.into_body(), 8192)
            .await
            .unwrap()
            .to_vec(),
    )
    .unwrap();
    let prv_frozen_json: Value = serde_json::from_str(&prv_frozen_text).unwrap();
    assert_eq!(
        prv_frozen_json["data"]["state"], "blocked",
        "{prv_frozen_json}"
    );
    assert_eq!(prv_frozen_json["data"]["selectable"], false);
    assert_eq!(prv_frozen_json["data"]["live_facts"]["frozen"], true);
    assert!(
        prv_frozen_json["data"]["reasons"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r == "frozen")
    );
    assert!(!prv_frozen_text.contains("prv-1"));
    assert!(!prv_frozen_text.contains("pool-main"));
    store
        .execute_for_test("DELETE FROM p10_admission_freezes WHERE scope='provider:prv-1'")
        .await
        .unwrap();

    // R2 #4: Active `global`/`launch` freeze MUST block non-owner grantee eligibility
    // with `selectable: false` and `live_facts.frozen: true` (zero owner metrics leaked!).
    store
        .p10_freeze_admission(&crate::store::admission_ledger::P10FreezeRequest {
            scope: "global".into(),
            capability: "launch".into(),
            reason: "r2-freeze-test".into(),
            in_flight_drained: false,
            min_reader_schema: 1,
            now_ms: now_ms + 10,
        })
        .await
        .unwrap();
    let frozen_resp = catalog_query(
        axum::extract::State(state.clone()),
        axum::extract::Extension(bob_auth),
        json!({"ref": "offering:off-granted", "facet": "eligibility"})
            .to_string()
            .into(),
    )
    .await;
    assert_eq!(frozen_resp.status(), axum::http::StatusCode::OK);
    let frozen_text = String::from_utf8(
        axum::body::to_bytes(frozen_resp.into_body(), 8192)
            .await
            .unwrap()
            .to_vec(),
    )
    .unwrap();
    let frozen_json: Value = serde_json::from_str(&frozen_text).unwrap();
    assert_eq!(frozen_json["data"]["state"], "blocked", "{frozen_json}");
    assert_eq!(frozen_json["data"]["selectable"], false);
    assert_eq!(frozen_json["data"]["live_facts"]["frozen"], true);
    assert!(
        frozen_json["data"]["reasons"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r == "frozen")
    );
    assert!(!frozen_text.contains("pool-main"));
    assert!(!frozen_text.contains("40000"));
    store
        .execute_for_test("DELETE FROM p10_admission_freezes WHERE scope='global'")
        .await
        .unwrap();

    // R2 #3: >64 historical bindings MUST NOT drop the active current-revision Call Policy binding!
    let deny_cp = json!({
        "classes": ["interactive"],
        "targets": ["codex"],
        "tiers": ["routine"],
        "risks": ["routine"],
        "efforts": ["medium"],
        "lineages": ["openai"],
        "offerings": [],
        "max_depth": 1,
        "design_rounds": 1,
        "implementation_rounds": 1,
        "defer_above_used_percent": 80,
        "remaining_floor_percent": 20,
        "max_age_seconds": 300
    })
    .to_string();
    let deny_cp_digest =
        crate::store::p10_management::compute_profile_payload_digest(&deny_cp, &[]).unwrap();
    store
        .p10_put_management_profile(
            &PutP10ManagementProfile {
                owner_user_id: owner.into(),
                kind: P10ProfileKind::CallPolicy,
                slug: "strict-deny".into(),
                expected_revision: 0,
                payload_json: deny_cp,
                dependencies: vec![],
                payload_digest: deny_cp_digest.clone(),
                archived: false,
                actor_id: format!("person:{owner}"),
                operation_id: "op-cp-strict-deny".into(),
                agent_session: None,
                portolan_base: None,
                portolan_digest: None,
                privileged: false,
                now_ms: now_ms + 20,
            },
            None,
        )
        .await
        .unwrap();
    store
        .execute_for_test(&format!(
            "INSERT INTO agents(owner_user_id,id,name,archived,current_revision,generation_key) VALUES ('{owner}','ag-many','Many Revs',FALSE,71,NULL)"
        ))
        .await
        .unwrap();
    for rev in 1..=71 {
        store
            .execute_for_test(&format!(
                r#"INSERT INTO agent_revisions VALUES ('{owner}','ag-many',{rev},1,'{{"runtime":"codex","backend_id":"codex.openai","account_id":"{acct_id}","model":null,"effort":null,"override_policy":{{}},"placement":{{}},"tools":[],"mcp_bindings":[],"skills":[],"budgets":{{}},"concurrency":1,"roles":["review"],"unattended_eligible":true}}')"#
            ))
            .await
            .unwrap();
        store
            .execute_for_test(&format!(
                "INSERT INTO p10_profile_bindings \
                 (owner_user_id,target_kind,target_id,target_revision,\
                  profile_kind,profile_slug,profile_revision,payload_digest,created_at_ms) \
                 VALUES ('{owner}','agent','ag-many',{rev},'call_policy','strict-deny',1,'{deny_cp_digest}',{})",
                now_ms + 20 + rev
            ))
            .await
            .unwrap();
    }
    let current_bindings = store
        .p10_list_current_target_bindings_with_profiles(owner)
        .await
        .unwrap();
    let gate_71 = adapters::p10_facets::resolve_call_policy_gate(
        "offering",
        "off-granted",
        Some(1),
        &["agent:ag-many".into()],
        &current_bindings,
    );
    assert_eq!(
        gate_71,
        adapters::p10_facets::CallPolicyGate::Denied { revision: 1 }
    );

    // R3 #1: 9 linked Agents on `off-nine` where ONLY the 9th Agent (`ag-n9`) has a denying
    // current Call Policy binding. Display `row["links"]` is truncated to 8 by `bound_links`,
    // so `attach_for_plan` MUST read untruncated `p.inputs.supply_links["off-nine"]` and
    // report `unresolved` / `selectable: false` (never skipping the 9th Agent!).
    store
        .execute_for_test(&format!(
            "INSERT INTO offerings VALUES ('{owner}','off-nine',1,'prv-1',1,'mdl-1',1,'{}')",
            off_payload("gpt-nine")
        ))
        .await
        .unwrap();
    for idx in 1..=9 {
        let aid = format!("ag-n{idx}");
        store
            .execute_for_test(&format!(
                "INSERT INTO agents(owner_user_id,id,name,archived,current_revision,generation_key) VALUES ('{owner}','{aid}','Agent N{idx}',FALSE,1,NULL)"
            ))
            .await
            .unwrap();
        store
            .execute_for_test(&format!(
                r#"INSERT INTO agent_revisions VALUES ('{owner}','{aid}',1,1,'{{"runtime":"codex","backend_id":"codex.openai","account_id":"{acct_id}","model":null,"effort":null,"override_policy":{{}},"placement":{{}},"tools":[],"mcp_bindings":[],"skills":[],"budgets":{{}},"concurrency":1,"roles":["review"],"unattended_eligible":true}}')"#
            ))
            .await
            .unwrap();
        store
            .execute_for_test(&format!(
                "INSERT INTO agent_offering_shortlists(owner_user_id,agent_id,agent_revision,offering_id,offering_revision,is_default) VALUES ('{owner}','{aid}',1,'off-nine',1,FALSE)"
            ))
            .await
            .unwrap();
    }
    // Bind ONLY the 9th Agent (`ag-n9`) to `strict-deny`.
    store
        .execute_for_test(&format!(
            "INSERT INTO p10_profile_bindings \
             (owner_user_id,target_kind,target_id,target_revision,\
              profile_kind,profile_slug,profile_revision,payload_digest,created_at_ms) \
             VALUES ('{owner}','agent','ag-n9',1,'call_policy','strict-deny',1,'{deny_cp_digest}',{})",
            now_ms + 200
        ))
        .await
        .unwrap();
    let nine_resp = catalog_query(
        axum::extract::State(state.clone()),
        axum::extract::Extension(auth),
        json!({"ref": "offering:off-nine", "facet": "eligibility"})
            .to_string()
            .into(),
    )
    .await;
    assert_eq!(nine_resp.status(), axum::http::StatusCode::OK);
    let nine_bytes = axum::body::to_bytes(nine_resp.into_body(), 8192)
        .await
        .unwrap();
    let nine_json: Value = serde_json::from_slice(&nine_bytes).unwrap();
    assert_eq!(nine_json["data"]["state"], "unresolved", "{nine_json}");
    assert_eq!(nine_json["data"]["selectable"], false);
}
