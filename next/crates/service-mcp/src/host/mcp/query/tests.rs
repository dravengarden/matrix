//! The recorded tasks and the engine cases of the old query, then the reads
//! of the new service behind the same batch.
use super::{super::sessions::tests as sessions, adapters::card, eval::Snapshot, *};
use std::sync::Arc;

fn fixture() -> Snapshot {
    let mut s = Snapshot::default();
    s.insert(card(
        "agent",
        "a",
        "A.one",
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
fn evaluate(q: Value, scope: &str) -> Result<Value> {
    let p = plan::parse(q)?;
    if p.q["describe"].is_string() {
        return schema::describe(&p, Profile::ALL);
    }
    eval::execute(scope, &p, &fixture())
}

/// tasks-v1.json is the old file. Named here is what has no source now.
#[test]
fn the_old_tasks_give_the_old_answers() {
    let gone = BTreeMap::from([
        ("1.5", "unknown_field"),      // configuration of a Device
        ("4.1", "source_unavailable"), // history of an Agent
        ("4.2", "source_unavailable"),
        ("4.4", "source_unavailable"),
    ]);
    let tasks: Vec<Value> = serde_json::from_str(include_str!("tasks-v1.json")).unwrap();
    assert_eq!(tasks.len(), 40);
    for task in tasks {
        let id = task["id"].as_str().unwrap();
        let actual = evaluate(task["q"].clone(), "caller").unwrap_or_else(problem);
        if let Some(code) = gone.get(id) {
            assert_eq!(actual["error"], *code, "{task}");
            continue;
        }
        if id == "1.8" {
            // The old card named its configuration sections as facets.
            assert!(actual.as_str().unwrap().contains("ServiceCard"));
            continue;
        }
        let value = actual
            .pointer(task["path"].as_str().unwrap())
            .unwrap_or_else(|| panic!("{task} {actual}"));
        if id.starts_with("1.") && task["path"] == "" {
            let expected = task["expected"].as_str().unwrap();
            assert!(value.as_str().unwrap().contains(expected), "{task} {value}");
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
fn bounded_batch_refusals_and_charged_planning() {
    let q = json!({"from":"agent","where":{"name":vec!["x".repeat(320);16],"ref":vec!["z".repeat(320);16]},"take":33});
    let error = narrow(EXPENSIVE, &q);
    assert_eq!(error["suggested"], json!({"describe":"agent"}));
    assert!(refusals(error, 16).to_string().len() < 8192);
    let b = Budget::default();
    let plan = plan::parse(json!({"ref":"agent:unknown"}));
    b.reserve("pin-failure", &[plan]).unwrap();
    assert!(b.extend("pin-failure", 300).is_err());
    assert_eq!(b.used(), 1);
}

#[test]
fn narrowing_keeps_the_predicate() {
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
fn replacing_a_card_updates_every_index() {
    let mut s = fixture();
    s.insert(card("agent", "a", "Updated", "blocked", json!({}), vec![]));
    for w in [
        json!({"state":"ok"}),
        json!({"link":{"rel":"account","where":{"name":"Public"}}}),
    ] {
        let p = plan::parse(json!({"from":"agent","where":w})).unwrap();
        assert_eq!(eval::execute("caller", &p, &s).unwrap()["total"], 0);
    }
}

#[test]
fn zero_is_a_stream_position_and_not_an_implicit_cursor() {
    let mut s = fixture();
    s.facets.insert(
        ("session:s".into(), "stream".into()),
        json!([{"position":0},{"position":1}]),
    );
    let read = |q| eval::execute("owner", &plan::parse(q).unwrap(), &s).unwrap();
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

fn one(door: &Door, q: Value) -> Value {
    batch(door, &Budget::default(), &json!({"queries":[q]})).unwrap()[0].take()
}

#[test]
fn the_reads_stay_with_the_caller_and_their_person() -> anyhow::Result<()> {
    let (_dir, mut door) = sessions::fixture_of("mine")?;
    // Another person than the owner of the service.
    assert_eq!(kinds(&door), ["session", "call", "model"]);
    assert_eq!(
        one(&door, json!({"from":"account"})),
        json!({"error":"not_found"})
    );
    let mut sources = super::super::reads::Sources::default();
    sources.owner = "me".into();
    sources.projects = vec![json!({"machine":"fixture","project":"demo"})];
    door.sources = Arc::new(sources);
    assert_eq!(
        one(&door, json!({"describe":"domains"})),
        "account machine session call model automation workspace"
    );
    for q in [
        json!({"from":"agent"}),
        json!({"describe":"offering"}),
        json!({"from":"session","expand":{"runtime":{"select":["ref"],"take":1}}}),
        json!({"ref":"session:foreign"}),
        json!({"ref":"session:absent"}),
        json!({"ref":"call:absent"}),
    ] {
        assert_eq!(one(&door, q.clone()), json!({"error":"not_found"}), "{q}");
    }
    let all = one(&door, json!({"from":"session"}));
    assert_eq!(all["total"], 2, "{all}");
    assert_eq!(all["items"][0]["ref"], "session:mine");
    assert_eq!(all["refine"]["state"], json!([["ok", 2]]));
    let card = one(&door, json!({"ref":"session:mine"}));
    assert_eq!(card["facts"]["runtime"], "codex", "{card}");
    assert_eq!(card["links"], json!(["machine:fixture"]));
    let etag = card["etag"].clone();
    assert_eq!(
        one(&door, json!({"ref":"session:mine","ifRev":etag})),
        json!({"ref":"session:mine","unchanged":true})
    );
    // The position of an event is the sequence of sessions.events.
    let stream = one(&door, json!({"ref":"session:mine","facet":"stream"}));
    assert_eq!(
        stream["data"],
        json!([{"position":0,"status":"recorded"}]),
        "{stream}"
    );
    _dir.1.write_with(|tx| {
        for seq in 2..=4 {
            sessions::frame_of(tx, "mine", seq, json!({"event":"turn_started"}))?;
        }
        tx.execute(
            "INSERT INTO automations(owner,id,title,revision,state,account,plan,every_ms,window_ms,binding)
             VALUES('me','a1','Nightly',2,'pending','test',x'7b7d',0,0,''),
             ('other','a2','Private',1,'active','test',x'7b7d',0,0,'')",
            [],
        )?;
        tx.execute("INSERT INTO service_paused(session,since) VALUES('mine',0)", [])?;
        Ok(())
    })?;
    let mut q = json!({"ref":"session:mine","facet":"stream","take":3});
    let first = one(&door, q.clone());
    q["cursor"] = first["next"].clone();
    let rest = one(&door, q);
    assert_eq!(
        (&first["data"][2]["position"], &rest["data"][0]["position"]),
        (&json!(2), &json!(3))
    );
    assert!(rest.get("next").is_none(), "{rest}");
    let since = one(
        &door,
        json!({"ref":"session:mine","facet":"stream","since":3}),
    );
    assert_eq!(since["data"], json!([]));
    let paused = one(
        &door,
        json!({"from":"session","where":{"state":"degraded"}}),
    );
    assert_eq!(paused["items"][0]["ref"], "session:mine");
    let found = one(&door, json!({"from":"automation"}));
    assert_eq!(found["total"], 1, "{found}");
    let facts = one(&door, json!({"ref":"automation:a1"}))["facts"].take();
    assert_eq!(
        facts,
        json!({"status":"pending","pending_revision":"2","approval_pending":true})
    );
    let model = one(&door, json!({"ref":"model:gpt-6.3-astra"}));
    assert_eq!(model["facts"], json!({"family":"astra","vendor":"openai"}));
    // No line to the Machines.
    assert_eq!(
        one(&door, json!({"from":"workspace"}))["error"],
        "source_unavailable"
    );
    let resolve = batch(
        &door,
        &Budget::default(),
        &json!({"queries":[{"ref":"route:r"}],"resolve":[{"ref":"route:r"}]}),
    );
    assert_eq!(resolve.unwrap(), json!([{"error":"not_found"}]));
    for bad in [
        json!({}),
        json!({"queries":[]}),
        json!({"queries":[{}],"x":1}),
    ] {
        assert_eq!(
            batch(&door, &Budget::default(), &bad),
            Err("invalid_query".into())
        );
    }
    door.binding.epoch += 1;
    assert!(kinds(&door).is_empty());
    let gone = batch(
        &door,
        &Budget::default(),
        &json!({"queries":[{"from":"session"}]}),
    );
    assert_eq!(gone, Err("not_found".into()));
    Ok(())
}

#[test]
fn owner_catalog_requires_offer_and_excludes_private_configuration() -> anyhow::Result<()> {
    let (_dir, mut door) = sessions::fixture_of("mine")?;
    let mut sources = super::super::reads::Sources::default();
    sources.resources = true;
    door.sources = Arc::new(sources);
    assert_eq!(kinds(&door), ["session", "call", "model"]);
    Arc::get_mut(&mut door.sources).unwrap().owner = "me".into();
    _dir.1.write_with(|tx| {
        for owner in ["me", "other"] {
            service_core::host::mcp::sessions::tests::seed(
                tx,
                owner,
                &[("codex".into(), "private".into())].into(),
            )?;
        }
        Ok(())
    })?;
    let service = one(&door, json!({"ref":"service:controller"}));
    assert_eq!(service["facts"], json!({"active":true}), "{service}");
    let runtime = one(&door, json!({"ref":"runtime:codex"}));
    assert_eq!(runtime["facts"], json!({"available":false}), "{runtime}");
    assert_eq!(runtime["state"], "blocked");
    for name in [
        "agent",
        "route",
        "provider",
        "skill",
        "mcp_server",
        "runtime",
        "service",
    ] {
        assert!(
            one(&door, json!({"describe":name})).get("error").is_none(),
            "{name}"
        );
        let page = one(&door, json!({"from":name}));
        assert!(page["total"].is_number(), "{page}");
        if name == "agent" {
            assert_eq!(page["total"], 1);
        }
        if name == "skill" {
            assert_eq!(page["total"], 5);
        }
        assert!(!page.to_string().contains("private"));
    }
    Ok(())
}
