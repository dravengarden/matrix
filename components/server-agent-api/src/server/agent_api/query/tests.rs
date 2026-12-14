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
        return schema::describe(&p, true);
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
    assert_eq!(cowboy::portolan::cards::sections("machine").count(), 44);
    assert_eq!(cowboy::portolan::cards::sections("service").count(), 76);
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
    state.hub.set_setting(
        crate::admin::PERMISSIONS_SETTING.into(),
        json!({"default_role":"owner","grants":[]}),
    );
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
    let basic = schema::declarations(false);
    assert!(!basic.contains("AgentCard"));
    assert!(!basic.contains("MachineSelect"));
    assert!(basic.contains("SessionCard"));
    assert!(schema::declarations(true).contains("MachineSelect"));
    let dir = plan::parse(json!({"describe":"domains"})).unwrap();
    assert_eq!(schema::describe(&dir, false).unwrap(), "session call model");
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
