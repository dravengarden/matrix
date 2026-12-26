use super::*;
use crate::core::{Hub, SessionOrigin, SessionRegistration};

fn session(hub: &Hub, id: &str, owner: Option<&str>, system: bool) {
    hub.create_session(SessionRegistration {
        id: id.into(),
        provider: "codex".into(),
        provider_account_id: Default::default(),
        provider_version: String::new(),
        provider_generation_digest: String::new(),
        provider_auth_generation: None,
        provider_behavior: None,
        machine_id: "hawk".into(),
        workspace_id: None,
        workspace_name: None,
        workspace_source_path: None,
        execution_binding: None,
        cwd: "/fixture".into(),
        title: String::new(),
        origin: SessionOrigin::Web,
        system,
        owner_user_id: owner.map(str::to_owned),
        owner_username: None,
    });
    hub.add_draft(
        id,
        "other session draft".into(),
        vec![],
        None,
        &crate::prompt_origin::RequestCaller::Person,
    );
    hub.push(id, Event::Update { update: json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"other session reply"}}) });
}

#[test]
fn session_filters_combine_exact_identity_with_unicode_metadata_search() {
    let hub = Hub::new();
    session(&hub, "s", Some("owner"), false);
    let mut meta = hub.session_info("s").unwrap().meta;
    meta.title = "检查 Cowboy MCP".into();
    meta.workspace_id = Some("project-id".into());
    assert!(
        ListFilter::parse(&json!({"query":"cowboy","provider":"codex","workspace":"project-id"}))
            .unwrap()
            .matches(&meta)
    );
    assert!(
        ListFilter::parse(&json!({"query":"检查"}))
            .unwrap()
            .matches(&meta)
    );
    assert!(
        !ListFilter::parse(&json!({"query":"cowboy","machine":"other"}))
            .unwrap()
            .matches(&meta)
    );
    for args in [
        json!({"query":""}),
        json!({"query":"x".repeat(257)}),
        json!({"provider":1}),
    ] {
        assert!(ListFilter::parse(&args).is_err());
    }
}

#[tokio::test]
async fn delegate_info_exposes_only_authorized_task_metadata() {
    let root = tempfile::tempdir().unwrap();
    let plugins = Arc::new(crate::plugin_catalog::PluginCatalog::open(root.path(), None).unwrap());
    let catalog = crate::provider_catalog::ProviderCatalog::open(root.path(), plugins).unwrap();
    let hub = Hub::new();
    session(&hub, "planner", Some("owner"), false);
    session(&hub, "executor", Some("owner"), false);
    session(&hub, "foreign", Some("other"), false);
    let delegation =
        json!({"task_id":"t3","owns":["src"],"planner":"planner","base":null,"contract":"v1"});
    let key = format!(
        "{}executor",
        crate::core::settings_keys::DELEGATION_TASK_PREFIX
    );
    hub.set_setting(key, delegation.clone());
    let info = async |caller| {
        read(
            &hub,
            &catalog,
            &hub.session_info(caller).unwrap().meta,
            "sessions.info",
            json!({"id":"executor"}),
        )
        .await
    };
    assert_eq!(info("planner").await.unwrap()["delegation"], delegation);
    assert_eq!(info("foreign").await, Err("not_found".into()));
}

#[tokio::test]
async fn content_reads_share_owner_visibility_and_never_wake_a_target() {
    let root = tempfile::tempdir().unwrap();
    let plugins = Arc::new(crate::plugin_catalog::PluginCatalog::open(root.path(), None).unwrap());
    let catalog = crate::provider_catalog::ProviderCatalog::open(root.path(), plugins).unwrap();
    let hub = Hub::new();
    for (id, owner, system) in [
        ("parent", Some("me"), false),
        ("mine", Some("me"), false),
        ("foreign", Some("other"), false),
        ("anonymous", None, false),
        ("system", Some("me"), true),
        ("closing", Some("me"), false),
    ] {
        session(&hub, id, owner, system);
    }
    hub.set_closing("closing", true);
    let parent = hub.session_info("parent").unwrap().meta;
    let before = hub.session_info("mine").unwrap();
    let drafts = read(
        &hub,
        &catalog,
        &parent,
        "sessions.drafts",
        json!({"session_id":"mine"}),
    )
    .await
    .unwrap();
    assert_eq!(drafts[0]["text"], "other session draft");
    let message = read(
        &hub,
        &catalog,
        &parent,
        "sessions.message",
        json!({"session_id":"mine","id":drafts[0]["id"],"chars":5}),
    )
    .await
    .unwrap();
    assert_eq!(message["text"], "other");
    assert_eq!(message["range"]["next"], 5);
    let events = read(
        &hub,
        &catalog,
        &parent,
        "sessions.events",
        json!({"session_id":"mine","kinds":["agent"]}),
    )
    .await
    .unwrap();
    assert_eq!(events["items"][0]["text"], "other session reply");
    let usage = read(
        &hub,
        &catalog,
        &parent,
        "sessions.usage",
        json!({"id":"mine"}),
    )
    .await
    .unwrap();
    assert_eq!(usage["account"], Value::Null); // unknown generation never guesses an account
    assert_eq!(usage["usage"], Value::Null);
    assert_eq!(
        hub.session_info("mine").unwrap().meta.status,
        before.meta.status
    );
    assert_eq!(
        hub.session_info("mine").unwrap().drafts_count,
        before.drafts_count
    );
    for id in ["foreign", "anonymous", "system", "closing", "missing"] {
        for (op, args) in [
            ("sessions.info", json!({"id":id})),
            ("sessions.usage", json!({"id":id})),
            ("sessions.queue", json!({"session_id":id})),
            ("sessions.drafts", json!({"session_id":id})),
            ("sessions.message", json!({"session_id":id,"id":"message"})),
            ("sessions.events", json!({"session_id":id})),
        ] {
            assert_eq!(
                read(&hub, &catalog, &parent, op, args).await,
                Err("not_found".into()),
                "{id} {op}"
            );
        }
    }
    assert_eq!(
        read(
            &hub,
            &catalog,
            &parent,
            "session.events",
            json!({"session_id":"mine"})
        ).await,
        Err(
            "invalid_argument: session_id is not accepted; options are after, before, limit, chars, kinds"
                .into()
        )
    );
    hub.set_closing("mine", true);
    assert_eq!(
        read(
            &hub,
            &catalog,
            &parent,
            "sessions.events",
            json!({"session_id":"mine"})
        )
        .await,
        Err("not_found".into())
    );
}

#[tokio::test]
async fn archived_history_is_paged_without_hydrating_or_waking_the_session() {
    const OWNER: &str = "0123456789abcdef0123456789abcdef";
    let root = tempfile::tempdir().unwrap();
    let store = crate::store::Store::connect("sqlite::memory:", root.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    store
        .insert_user(&crate::store::ProductUser {
            id: OWNER.into(),
            username: "reader".into(),
            password_algo: "fixture".into(),
            password_hash: "unused".into(),
            created_at_ms: 1,
            updated_at_ms: 1,
            disabled_at_ms: None,
        })
        .await
        .unwrap();
    let hub = Hub::new();
    session(&hub, "parent", Some(OWNER), false);
    session(&hub, "archived", Some(OWNER), false);
    let parent = hub.session_info("parent").unwrap().meta;
    let before = hub.session_info("archived").unwrap();
    store.insert_session(&before.meta).await.unwrap();
    let events: Vec<_> = (0..130)
        .map(|seq| Envelope {
            session_id: "archived".into(),
            seq,
            cmid: None,
            event: Event::TurnEnd {
                usage: None,
                stop_reason: format!("saved-{seq}"),
            },
        })
        .collect();
    store
        .upsert_event_batch(&events, &HashMap::from([("archived".into(), 130)]))
        .await
        .unwrap();
    let cold_hub = Hub::new();
    let mut archived_meta = before.meta.clone();
    archived_meta.status = crate::core::Status::Exited;
    cold_hub.restore_reconciling_runtime_with_cold_tails(
        vec![crate::core::RestoredSession {
            meta: archived_meta,
            log: vec![],
            event_count: 130,
            reached_start: true,
            next_seq: 130,
            queue: vec![],
            drafts: vec![],
            config_options: None,
            config_preferences: json!({}),
            mobile_review_state: json!({}),
            folder_id: None,
            last_event_at_ms: None,
        }],
        &HashMap::from([(
            "archived".into(),
            crate::core::ColdRestoreProjection::default(),
        )]),
    );
    let plugins = Arc::new(crate::plugin_catalog::PluginCatalog::open(root.path(), None).unwrap());
    let catalog = crate::provider_catalog::ProviderCatalog::open(root.path(), plugins).unwrap();
    let query = json!({"session_id":"archived"});
    assert_eq!(
        read(
            &cold_hub,
            &catalog,
            &parent,
            "sessions.events",
            query.clone()
        )
        .await,
        Err("session_unavailable".into())
    );
    cold_hub.set_residency_store(store.clone());
    let hot = read(&cold_hub, &catalog, &parent, "sessions.events", query)
        .await
        .unwrap();
    assert!(!hot["items"].as_array().unwrap().is_empty());
    let mut args = json!({"session_id":"archived","limit":100});
    let mut all = Vec::new();
    for _ in 0..4 {
        let page = history(&hub, Some(&store), &parent, true, args.clone())
            .await
            .unwrap();
        assert_eq!(page["source"], "durable");
        all.extend(
            page["items"]
                .as_array()
                .unwrap()
                .iter()
                .map(|item| item["seq"].as_u64().unwrap()),
        );
        if page["next"].is_null() {
            assert_eq!(page["reached_start"], true);
            break;
        }
        args["before"] = page["next"]["before"].clone();
    }
    all.sort_unstable();
    assert_eq!(all, (0..130).collect::<Vec<_>>());
    let after = hub.session_info("archived").unwrap();
    assert_eq!(after.event_count, before.event_count);
    assert_eq!(after.meta.status, before.meta.status);
    let detail_args = json!({"session_id":"archived","seq":80,"path":"/stop_reason","chars":4});
    let detail = super::super::event_reads::read(&hub, Some(&store), &parent, true, &detail_args)
        .await
        .unwrap();
    assert_eq!(detail["source"], "durable");
    assert_eq!(detail["page"]["data"], "save");
    let next = super::super::event_reads::read(&hub,Some(&store),&parent,true,
        &json!({"session_id":"archived","seq":80,"path":"/stop_reason","offset":4,"expected":detail["revision"]})).await.unwrap();
    assert_eq!(next["page"]["data"], "d-80");
    assert_eq!(
        super::super::event_reads::read(
            &hub,
            Some(&store),
            &parent,
            true,
            &json!({"session_id":"archived","seq":80,"expected":"old"})
        )
        .await,
        Err("revision_conflict: the event revision changed; re-read the event without expected and use its new revision".into())
    );
    let found = super::super::event_reads::search(
        &hub,
        Some(&store),
        &parent,
        true,
        &json!({"session_id":"archived","query":"saved-8","limit":2}),
    )
    .await
    .unwrap();
    assert_eq!(found["matches"][0]["seq"], 89);
    assert_eq!(found["matches"][1]["seq"], 88);
    assert_eq!(found["next_before"], 88);
    let empty = super::super::event_reads::search(
        &hub,
        Some(&store),
        &parent,
        true,
        &json!({"session_id":"archived","query":"absent"}),
    )
    .await
    .unwrap();
    // One call scans the whole short history, so an empty result is final.
    assert_eq!(empty["matches"], json!([]));
    assert_eq!(empty["scanned"], 130);
    assert!(empty["next_before"].is_null());
    assert_eq!(empty["reached_start"], true);
    let cased = super::super::event_reads::search(
        &hub,
        Some(&store),
        &parent,
        true,
        &json!({"session_id":"archived","query":"SAVED-12"}),
    )
    .await
    .unwrap();
    assert_eq!(cased["matches"], json!([]));
    let folded = super::super::event_reads::search(
        &hub,
        Some(&store),
        &parent,
        true,
        &json!({"session_id":"archived","query":"saved-12","limit":20}),
    )
    .await
    .unwrap();
    let seqs: Vec<_> = folded["matches"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["seq"].as_u64().unwrap())
        .collect();
    assert_eq!(seqs, [129, 128, 127, 126, 125, 124, 123, 122, 121, 120, 12]);
    assert!(folded["next_before"].is_null());
    let mut foreign = parent.clone();
    foreign.owner_user_id = Some("other".into());
    assert_eq!(
        super::super::event_reads::read(&hub, Some(&store), &foreign, true, &detail_args).await,
        Err("not_found: session not found or not visible; discover current IDs with matrix.sessions.list()".into())
    );
    assert_eq!(
        super::super::event_reads::search(
            &hub,
            Some(&store),
            &foreign,
            true,
            &json!({"session_id":"archived","query":"saved"})
        )
        .await,
        Err("not_found".into())
    );
    assert_eq!(
        history(&hub, Some(&store), &foreign, true, args.clone()).await,
        Err("not_found".into())
    );
    hub.set_closing("archived", true);
    assert_eq!(
        history(&hub, Some(&store), &parent, true, args).await,
        Err("not_found".into())
    );
    assert_eq!(
        history(&hub, Some(&store), &parent, false, json!({"after":0})).await,
        Err(
            "invalid_argument: after is not accepted; options are before, limit, chars, kinds (history pages backward with before; use events() for forward after)"
                .into()
        )
    );
}

#[tokio::test]
async fn search_scans_past_byte_bounded_history_pages_to_the_start() {
    const OWNER: &str = "0123456789abcdef0123456789abcdef";
    let root = tempfile::tempdir().unwrap();
    let store = crate::store::Store::connect("sqlite::memory:", root.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    store
        .insert_user(&crate::store::ProductUser {
            id: OWNER.into(),
            username: "reader".into(),
            password_algo: "fixture".into(),
            password_hash: "unused".into(),
            created_at_ms: 1,
            updated_at_ms: 1,
            disabled_at_ms: None,
        })
        .await
        .unwrap();
    let hub = Hub::new();
    session(&hub, "parent", Some(OWNER), false);
    session(&hub, "large", Some(OWNER), false);
    let parent = hub.session_info("parent").unwrap().meta;
    store
        .insert_session(&hub.session_info("large").unwrap().meta)
        .await
        .unwrap();
    // 300 records of ~4 KiB overflow the 512 KiB page byte bound, so storage
    // returns short pages long before the history start.
    let events: Vec<_> = (0..300)
        .map(|seq| Envelope {
            session_id: "large".into(),
            seq,
            cmid: None,
            event: Event::TurnEnd {
                usage: None,
                stop_reason: format!("{}{seq}", "x".repeat(4096)),
            },
        })
        .collect();
    store
        .upsert_event_batch(&events, &HashMap::from([("large".into(), 300)]))
        .await
        .unwrap();
    let search =
        |query: &str| json!({"session_id":"large","query":query,"chars":query.len().max(8)});
    let empty =
        super::super::event_reads::search(&hub, Some(&store), &parent, true, &search("absent"))
            .await
            .unwrap();
    assert_eq!(empty["scanned"], 300);
    assert!(empty["next_before"].is_null());
    assert_eq!(empty["reached_start"], true);
    let oldest =
        super::super::event_reads::search(&hub, Some(&store), &parent, true, &search("x0"))
            .await
            .unwrap();
    assert_eq!(oldest["matches"][0]["seq"], 0);
}

#[test]
fn session_list_pages_signal_truncation_and_resume_after_the_cursor() {
    let hub = Hub::new();
    for index in 0..5 {
        session(&hub, &format!("s{index}"), Some("me"), false);
    }
    session(&hub, "s2-system", Some("me"), true);
    session(&hub, "s3-foreign", Some("other"), false);
    let page = |args: Value| list(&hub, Some("me"), &args).unwrap();
    let ids = |page: &Value| -> Vec<String> {
        page["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|view| view["id"].as_str().unwrap().to_owned())
            .collect()
    };
    // A full page is never mistaken for the whole set.
    let first = page(json!({"limit":2}));
    assert_eq!(ids(&first), ["s0", "s1"]);
    assert_eq!(first["next"], "s1");
    let second = page(json!({"limit":2,"after":first["next"]}));
    assert_eq!(ids(&second), ["s2", "s3"]);
    assert_eq!(second["next"], "s3");
    // An exactly full final page ends the set; hidden rows are not counted.
    let last = page(json!({"limit":1,"after":"s3"}));
    assert_eq!(ids(&last), ["s4"]);
    assert_eq!(last["next"], Value::Null);
    let all = page(json!({}));
    assert_eq!(ids(&all), ["s0", "s1", "s2", "s3", "s4"]);
    assert_eq!(all["next"], Value::Null);
    let filtered = page(json!({"limit":1,"query":"s4"}));
    assert_eq!(ids(&filtered), ["s4"]);
    assert_eq!(filtered["next"], Value::Null);
    assert!(list(&hub, Some("me"), &json!({"limit":0})).is_err());
    assert!(list(&hub, Some("me"), &json!({"cursor":"s1"})).is_err());
}

#[tokio::test]
async fn sessions_event_errors_explain_json_shape_and_string_windows_clamp() {
    let hub = Hub::new();
    session(&hub, "parent", Some("owner"), false);
    session(&hub, "child", Some("owner"), false);
    let parent = hub.session_info("parent").unwrap().meta;
    let (events, _) = hub.log_window("child", None, None, 20, |_| true).unwrap();
    let seq = events
        .iter()
        .find(|event| matches!(event.event, Event::Update { .. }))
        .unwrap()
        .seq;
    let args = json!({"session_id":"child","seq":seq,"offset":3500,"chars":4000});
    let error = super::super::event_reads::read(&hub, None, &parent, true, &args)
        .await
        .unwrap_err();
    let error = call_error("sessions.event", &args.to_string(), error);
    assert_eq!(error["code"], "invalid_cursor");
    let message = error["message"].as_str().unwrap();
    for hint in [
        "offset 3500",
        "object",
        "total",
        "path",
        "describe:true",
        "keys",
        "update",
        "chars only windows string paths",
        "received",
        "matrix_read({help:\"sessions\"})",
    ] {
        assert!(message.contains(hint), "{message}");
    }
    let mut args = args;
    args["path"] = json!("/update/content/text");
    let window = super::super::event_reads::read(&hub, None, &parent, true, &args)
        .await
        .unwrap();
    let total = "other session reply".chars().count();
    assert_eq!(window["page"]["data"], "");
    assert_eq!(
        window["page"]["range"],
        json!({"offset":total,"total":total,"next":null})
    );
    args["offset"] = json!(1.5);
    assert!(
        super::super::event_reads::read(&hub, None, &parent, true, &args)
            .await
            .unwrap_err()
            .starts_with("invalid_argument: offset")
    );
    args["offset"] = json!(-1);
    assert!(
        super::super::event_reads::read(&hub, None, &parent, true, &args)
            .await
            .unwrap_err()
            .starts_with("invalid_argument: offset")
    );
    let missing = json!({"session_id":"child","seq":seq+100});
    let error = super::super::event_reads::read(&hub, None, &parent, true, &missing)
        .await
        .unwrap_err();
    assert!(
        error.starts_with("not_found: event seq not found"),
        "{error}"
    );
    let absent = json!({"session_id":"missing","seq":seq});
    let error = super::super::event_reads::read(&hub, None, &parent, true, &absent)
        .await
        .unwrap_err();
    assert!(error.starts_with("not_found: session not found"), "{error}");
}

#[tokio::test]
async fn message_reads_steer_numeric_seq_and_missing_ids_toward_events() {
    let root = tempfile::tempdir().unwrap();
    let plugins = Arc::new(crate::plugin_catalog::PluginCatalog::open(root.path(), None).unwrap());
    let catalog = crate::provider_catalog::ProviderCatalog::open(root.path(), plugins).unwrap();
    let hub = Hub::new();
    session(&hub, "parent", Some("me"), false);
    session(&hub, "mine", Some("me"), false);
    let parent = hub.session_info("parent").unwrap().meta;

    let num_err = read(
        &hub,
        &catalog,
        &parent,
        "sessions.message",
        json!({"session_id":"mine","id":136}),
    )
    .await
    .unwrap_err();
    assert!(
        num_err.starts_with("invalid_argument: id must be a string message_id;")
            && num_err.contains("sessions.event(session_id, seq,"),
        "{num_err}"
    );

    let missing_err = read(
        &hub,
        &catalog,
        &parent,
        "sessions.message",
        json!({"session_id":"mine","id":"136"}),
    )
    .await
    .unwrap_err();
    assert!(
        missing_err.starts_with("not_found: message reads queued/draft messages")
            && missing_err.contains("sessions.event(session_id, seq,"),
        "{missing_err}"
    );

    let self_err = read(&hub, &catalog, &parent, "session.message", json!({"id":42}))
        .await
        .unwrap_err();
    assert!(self_err.contains("session.event(seq,"), "{self_err}");
}

#[tokio::test]
async fn the_rows_of_an_actors_session_read_like_those_of_the_hub() {
    use crate::core::{ActorRow, ActorRows, ActorView};
    let root = tempfile::tempdir().unwrap();
    let plugins = Arc::new(crate::plugin_catalog::PluginCatalog::open(root.path(), None).unwrap());
    let catalog = crate::provider_catalog::ProviderCatalog::open(root.path(), plugins).unwrap();
    let hub = Hub::new();
    session(&hub, "hub", Some("me"), false);
    session(&hub, "actor", Some("me"), false);
    session(&hub, "foreign", Some("other"), false);
    let person = &crate::prompt_origin::RequestCaller::Person;
    hub.set_paused("hub", true);
    hub.submit(
        "hub",
        "queued text".into(),
        vec![],
        Some("c".into()),
        person,
    );
    let (queue, drafts) = hub.queue_and_drafts("hub", |_| true).unwrap();
    assert_eq!((queue.len(), drafts.len()), (1, 1));
    // Without their texts the rows are not known, and not empty either.
    let bare = |rows: &[_]| -> Vec<ActorRow> {
        let bare = |row| ActorRow::new(Clone::clone(row), false);
        rows.iter().map(bare).collect()
    };
    let mut rows = ActorRows {
        queue: bare(&queue),
        drafts: bare(&drafts),
        ..ActorRows::default()
    };
    for id in ["actor", "foreign"] {
        hub.show_actor(id, Some(ActorView::default()));
    }
    hub.show_actor_rows("actor", rows.clone());
    let parent = hub.session_info("hub").unwrap().meta;
    let ask =
        |method: &'static str, args: serde_json::Value| read(&hub, &catalog, &parent, method, args);
    for method in ["sessions.queue", "sessions.drafts"] {
        let answer = ask(method, json!({"session_id":"actor"})).await;
        assert!(answer.unwrap_err().starts_with("queue_unavailable"));
    }
    for (row, own) in rows.all_mut().zip(queue.iter().chain(&drafts)) {
        row.give(own.text.clone(), own.content.clone());
    }
    for id in ["actor", "foreign"] {
        hub.show_actor_rows(id, rows.clone());
    }
    for method in ["sessions.queue", "sessions.drafts"] {
        let own = ask(method, json!({"session_id":"hub"})).await.unwrap();
        let actor = ask(method, json!({"session_id":"actor"})).await.unwrap();
        assert_eq!(own, actor);
        let id = &own[0]["id"];
        let own = ask("sessions.message", json!({"session_id":"hub","id":id})).await;
        let actor = ask("sessions.message", json!({"session_id":"actor","id":id})).await;
        assert_eq!(own.unwrap(), actor.unwrap());
        let foreign = ask(method, json!({"session_id":"foreign"})).await;
        assert_eq!(foreign.unwrap_err(), "not_found");
    }
}

#[tokio::test]
async fn transcript_view_agent_reads_match_and_recheck_visibility() {
    use crate::core::TranscriptView;
    use crate::store::fixtures::TranscriptHome;
    use std::cell::Cell;

    let dir = tempfile::tempdir().unwrap();
    let url = format!("sqlite://{}?mode=rwc", dir.path().join("main.db").display());
    let store = crate::store::Store::connect(&url, dir.path().join("images"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    let hub = Hub::new();
    session(&hub, "s", None, false);
    let meta = hub.session_info("s").unwrap().meta;
    store.insert_session(&meta).await.unwrap();
    let (rows, _) = hub.snapshot("s").unwrap();
    let next = rows.last().unwrap().seq + 1;
    store
        .upsert_event_batch(&rows, &HashMap::from([("s".into(), next)]))
        .await
        .unwrap();
    let home = TranscriptHome::new(&store).await;
    home.take(&store, "s", &[]).await;
    let mut view = TranscriptView::open(store.clone(), "s").await.unwrap();
    for (op, args) in [
        ("session.history", json!({})),
        ("sessions.search", json!({"session_id":"s","query":"reply"})),
    ] {
        let expected = event_reads::transcript(&hub, Some(&store), &meta, op, args.clone()).await;
        let actual = actor_transcript(&mut view, || Some(meta.clone()), &meta, op, args).await;
        assert_eq!(actual.unwrap(), expected.unwrap());
    }
    let event = Event::TurnEnd {
        stop_reason: "finished".into(),
        usage: None,
    };
    hub.push("s", event.clone());
    view.observe(
        next,
        Some(Envelope {
            session_id: "s".into(),
            seq: next,
            event,
            cmid: None,
        }),
    )
    .unwrap();
    let query = json!({"seq":next,"path":"/stop_reason"});
    for (op, args) in [
        ("session.event", query.clone()),
        ("session.history", json!({})),
        ("session.search", json!({"query":"finished"})),
    ] {
        let expected = event_reads::transcript(&hub, None, &meta, op, args.clone()).await;
        let actual = actor_transcript(&mut view, || Some(meta.clone()), &meta, op, args).await;
        assert_eq!(actual.unwrap(), expected.unwrap());
    }
    let recent = actor_transcript(
        &mut view,
        || Some(meta.clone()),
        &meta,
        "session.events",
        json!({"after":next - 1}),
    )
    .await
    .unwrap();
    assert_eq!(recent["items"][0]["seq"], next);
    let checked = Cell::new(false);
    let current = || {
        let mut now = meta.clone();
        if checked.replace(true) {
            now.owner_user_id = Some("other".into());
        }
        Some(now)
    };
    let lost = actor_transcript(&mut view, current, &meta, "session.event", query).await;
    assert_eq!(lost.unwrap_err(), "not_found");
    let wrong = actor_transcript(
        &mut view,
        || Some(meta.clone()),
        &meta,
        "sessions.history",
        json!({"session_id":"foreign"}),
    )
    .await;
    assert_eq!(wrong.unwrap_err(), "not_found");
}

#[tokio::test]
async fn transcript_view_skips_unknown_events_across_page_boundaries() {
    use crate::core::TranscriptView;
    use crate::store::fixtures::TranscriptHome;

    let dir = tempfile::tempdir().unwrap();
    let url = format!("sqlite://{}?mode=rwc", dir.path().join("main.db").display());
    let store = crate::store::Store::connect(&url, dir.path().join("images"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    let hub = Hub::new();
    session(&hub, "s", None, false);
    let meta = hub.session_info("s").unwrap().meta;
    store.insert_session(&meta).await.unwrap();
    let home = TranscriptHome::new(&store).await;
    home.take(&store, "s", &[]).await;
    let rows = (0..10)
        .map(|seq| Envelope {
            session_id: "s".into(),
            seq,
            cmid: None,
            event: Event::TurnEnd {
                stop_reason: format!("saved-{seq}"),
                usage: None,
            },
        })
        .collect();
    home.append("s", rows).await;
    // Simulate a downgrade. The middle run covers a whole fetch and its lookahead.
    let changed = cowboy::actor_ledger::Connection::open(home.path().join("home.sqlite3"))
        .unwrap()
        .execute(
            r#"UPDATE core_transcript_rows SET event_kind='later', payload='{"kind":"later"}'
                    WHERE session_id='s' AND seq IN (0,3,4,5,6,9)"#,
            [],
        )
        .unwrap();
    assert_eq!(changed, 6);

    let mut view = TranscriptView::open(store.clone(), "s").await.unwrap();
    let expected = store.history_page("s", 10, 10).await.unwrap();
    assert_eq!(
        expected.0.iter().map(|e| e.seq).collect::<Vec<_>>(),
        [1, 2, 7, 8]
    );
    assert_eq!(
        json!(view.history_page(10, 10).await.unwrap()),
        json!(expected)
    );
    // Unknown rows do not consume any of the four visible slots.
    assert_eq!(
        json!(view.history_page(10, 4).await.unwrap()),
        json!(expected)
    );
    let (first, cursor, start) = view.history_page(10, 3).await.unwrap();
    assert_eq!(json!(first), json!(expected.0[1..]));
    assert_eq!((cursor, start), (Some(2), false));
    let last = view.history_page(2, 3).await.unwrap();
    assert_eq!(
        json!(last),
        json!(store.history_page("s", 2, 3).await.unwrap())
    );
    assert_eq!((last.1, last.2), (Some(1), false));
    let end = view.history_page(1, 3).await.unwrap();
    assert_eq!(
        json!(end),
        json!(store.history_page("s", 1, 3).await.unwrap())
    );
    assert!(end.0.is_empty() && end.1.is_none() && end.2);
    assert_eq!(
        json!(view.snapshot(meta.status).await.unwrap()),
        json!((&expected.0, expected.2))
    );
    let window = view.log_window(meta.status, None, None, 10).await.unwrap();
    assert_eq!(json!(window), json!((&expected.0, expected.2)));

    for seq in [0, 4, 9] {
        let args = json!({"seq":seq});
        let error = actor_transcript(
            &mut view,
            || Some(meta.clone()),
            &meta,
            "session.event",
            args,
        )
        .await
        .unwrap_err();
        assert!(error.starts_with("not_found:"), "{error}");
    }
    let args = json!({"query":"saved-"});
    let search = event_reads::transcript(&hub, Some(&store), &meta, "session.search", args.clone())
        .await
        .unwrap();
    let actual = actor_transcript(
        &mut view,
        || Some(meta.clone()),
        &meta,
        "session.search",
        args,
    )
    .await
    .unwrap();
    assert_eq!(actual["scanned"], 4);
    assert_eq!(actual, search);
}
