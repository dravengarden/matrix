//! No road on which a session begins another one passes by what its owner
//! ticked for agents.
use super::super::control::{
    Order,
    copies::Options,
    create::{No, Wanted},
};
use super::*;
use crate::generated::{
    Create, CreateTag, Fork, ForkTag, ForkTarget, Handoff, Prompt, PromptTag, Request, SetOption,
    SetOptionTag,
};
use crate::join::project::Project;
use crate::join::{ProviderKind, manage::Offers};
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Arc};

fn offers() -> Offers {
    Offers {
        session_replace: true,
        fork: true,
        fork_target: true,
        ..Offers::default()
    }
}

fn lab() -> Result<(tempfile::TempDir, Joined)> {
    let dir = tempfile::tempdir()?;
    let db = ledger::Journal::create(&dir.path().join("db"), &dir.path().join("stamp"))?;
    Joined::install_events(&db)?;
    let project = Project {
        name: "demo".into(),
        machine: "node".into(),
        source_path: "/demo".into(),
    };
    let members = ["codex", "antigravity", "claude-code"].map(|provider| {
        let scope = format!("of-{provider}");
        let mut service = Joined::new(db.clone(), Arc::default(), scope.clone())
            .with_projects(std::slice::from_ref(&project), "node")
            // The host gives an account of its own only to the opened build.
            .with_own_subscription(cfg!(feature = "claude-open") && provider == "claude-code")
            .with_profiles(true)
            .with_offers(offers());
        Arc::make_mut(&mut service.provider_kinds).insert("c".into(), ProviderKind::Claude);
        Arc::make_mut(&mut service.provider_kinds).insert("d".into(), ProviderKind::Codex);
        (scope, (provider.to_owned(), service))
    });
    let mut root = Joined::new(db.clone(), Arc::default(), "of-codex".into())
        .directory(BTreeMap::from(members))
        .with_profiles(true)
        .with_offers(offers());
    Arc::make_mut(&mut root.provider_kinds).insert("c".into(), ProviderKind::Claude);
    db.write_with(|tx| {
        for (session, provider, digest) in [
            ("n-codex", "codex", "d"),
            ("n-grok", "grok", "g"),
            ("n-high", "codex", "d"),
            ("n-claude", "claude-code", "c"),
        ] {
            let scope = format!("project/of-{provider}/demo");
            let reg = json!({"owner":{"Person":"me"},"provider":provider,"digest":digest,"creation":"one","scope":scope});
            tx.execute(
                "INSERT INTO service_sessions VALUES(?,?)",
                (session, serde_json::to_vec(&reg)?),
            )?;
            tx.execute(
                "INSERT INTO service_projects(session,machine,root) VALUES(?,'node','/demo')",
                [session],
            )?;
        }
        Ok(())
    })?;
    // They rest, with nothing in their queues.
    let state = json!({"cursor":{"queue":[]}}).to_string();
    for session in ["n-codex", "n-grok", "n-high", "n-claude"] {
        let turn = json!({"actor":format!("session:{session}"),"input_id":"i","source_pos":1,"expected_rev":0,
            "proposal":{"answer":{"tag":"accepted"},"state":state,"log":[],"messages":[],"timers":[],"effects":[]}});
        let input = json!({"tag":"message","payload":"{}"});
        db.clone().command_with(
            serde_json::from_value(turn)?,
            &serde_json::from_value(input)?,
            |_| Ok(()),
        )?;
    }
    Ok((dir, root))
}

/// The ticks of the owner for the sessions of one provider.
fn tick(s: &Joined, provider: &str, targets: &[&str], enabled: bool) -> Result<()> {
    s.db.write_with(|tx| {
        let mut row = agent_defaults::read(tx, "me", provider)?;
        row.settings = Some(serde_json::from_value(
            json!({"enabled":enabled,"targets":targets,"preferred":"auto","concurrent":1,"per_turn":4}),
        )?);
        let done = agent_defaults::change(
            tx,
            &Default::default(),
            "me",
            row,
            3,
            &["codex", "antigravity", "claude-code"],
            true,
        )?;
        ensure!(done.is_ok(), "{:?}", done.err());
        Ok(())
    })
}

fn code<T>(done: Result<T>) -> String {
    done.map_or_else(
        |error| {
            error
                .downcast_ref::<No>()
                .map_or_else(|| error.to_string(), |no| no.0.to_owned())
        },
        |_| "ready".into(),
    )
}

fn prepare(s: &Joined, caller: &str, provider: &str, preset: Option<&str>) -> String {
    let wanted = Wanted {
        provider: Some(provider.into()),
        preset: preset.map(str::to_owned),
        project: Some("demo".into()),
        machine: Some("node".into()),
        first: Some("work".into()),
        ..Wanted::default()
    };
    code(s.prepare_session(caller, "mcp:one", &wanted))
}

fn create(provider: &str) -> Request {
    Request::Create(Create {
        title: None,
        agent: None,
        sources: None,
        tag: CreateTag::Create,
        operation: "mcp:one".into(),
        session: "n-new".into(),
        provider: provider.into(),
        project: Some("demo".into()),
        first: Some("work".into()),
        model: None,
        effort: None,
        mode: None,
    })
}

#[test]
fn a_session_begins_only_what_its_owner_ticked() -> Result<()> {
    let (_dir, s) = lab()?;
    assert_eq!(prepare(&s, "n-codex", "codex", None), "ready");
    assert_eq!(prepare(&s, "n-codex", "antigravity", None), "ready");
    // Nothing is ticked. A caller whose provider has no ticks is no way around.
    for caller in ["n-codex", "n-grok", "n-claude"] {
        for preset in [None, Some("claude-code/opus-high")] {
            let said = prepare(&s, caller, "claude-code", preset);
            assert_eq!(said, closed(), "{caller}");
        }
    }
    tick(&s, "codex", &["claude-code"], true)?;
    assert_eq!(prepare(&s, "n-codex", "claude-code", None), open());
    assert_eq!(prepare(&s, "n-codex", "codex", None), UNTICKED);
    assert_eq!(prepare(&s, "n-codex", "antigravity", None), UNTICKED);
    assert_eq!(prepare(&s, "n-claude", "claude-code", None), closed());
    // The session itself may have less than its owner allows.
    s.db.write_with(|tx| {
        let rule = json!({"session":"n-codex","provider":"codex","base":1,"revision":1,"rules":{"targets":["codex"]}});
        tx.execute("INSERT INTO service_session_tools VALUES('n-codex',?)", [rule.to_string()])?;
        Ok(())
    })?;
    assert_eq!(prepare(&s, "n-codex", "claude-code", None), closed());
    tick(&s, "codex", &["codex", "claude-code"], false)?;
    assert_eq!(prepare(&s, "n-codex", "codex", None), UNTICKED);
    Ok(())
}
// Without the opening Claude is for a person alone, ticked or not.
fn closed() -> &'static str {
    if cfg!(feature = "claude-open") {
        UNTICKED
    } else {
        "provider_refused"
    }
}
fn open() -> &'static str {
    if cfg!(feature = "claude-open") {
        "ready"
    } else {
        "provider_refused"
    }
}

/// Copies and changes of the agent arrive here with the order of a session,
/// and what an earlier tick let in asks again before its first worker.
#[tokio::test]
async fn the_store_asks_again() -> Result<()> {
    let (_dir, s) = lab()?;
    let service = s.members["of-antigravity"].1.clone();
    tick(&s, "codex", &["codex"], true)?;
    let caller = Principal::Agent("n-codex".into());
    let direct = service
        .accept_all(
            caller.clone(),
            &create("antigravity"),
            None,
            None,
            None,
            None,
        )
        .await;
    assert_eq!(code(direct), UNTICKED);
    let reg = |provider: &str| -> Result<Registration> {
        Ok(serde_json::from_value(
            json!({"owner":{"Person":"me"},"provider":provider,"digest":"d","creation":"one"}),
        )?)
    };
    s.db.write_with(|tx| {
        tx.execute(
            "INSERT INTO service_ops(session,id,principal) VALUES('n-new',?,?)",
            (command("one"), serde_json::to_vec(&caller)?),
        )?;
        let again = service.refuses_first_start(tx, "n-new", &reg("antigravity")?)?;
        assert_eq!(again.map(|r| r.0), Some(UNTICKED));
        assert!(
            service
                .refuses_first_start(tx, "n-new", &reg("codex")?)?
                .is_none()
        );
        // A person was never asked for a tick.
        tx.execute(
            "UPDATE service_ops SET principal=?",
            [serde_json::to_vec(&Principal::Person("me".into()))?],
        )?;
        assert!(
            service
                .refuses_first_start(tx, "n-new", &reg("antigravity")?)?
                .is_none()
        );
        Ok(())
    })
}

/// What only a person starts at a provider.
struct Persons {
    provider: &'static str,
    /// A session that runs it.
    source: &'static str,
    model: &'static str,
    effort: Option<&'static str>,
    code: &'static str,
}

const FABLE: Persons = Persons {
    provider: "claude-code",
    source: "n-claude",
    model: "claude-fable-5-2[1m]",
    effort: None,
    code: "fable_explicit_user_request_required",
};
const ASTRA: Persons = Persons {
    provider: "codex",
    source: "n-high",
    model: "gpt-6.3-astra[1m]",
    effort: Some("max"),
    code: "astra_max_approval_required",
};

impl Persons {
    /// Claude is there only in the opened build.
    fn all() -> impl Iterator<Item = Self> {
        [ASTRA, FABLE]
            .into_iter()
            .filter(|p| p.provider == "codex" || cfg!(feature = "claude-open"))
    }

    fn target(&self, more: &Value) -> Result<ForkTarget> {
        let mut all = json!({"provider":self.provider,"account":format!("of-{}", self.provider),
            "project":"demo","linked":true});
        for (name, value) in more.as_object().unwrap() {
            all[name] = value.clone();
        }
        Ok(serde_json::from_value(all)?)
    }

    fn named(&self) -> Value {
        self.effort.map_or_else(
            || json!({"model":self.model}),
            |effort| json!({"model":self.model,"effort":effort}),
        )
    }

    /// A saved agent of the owner.
    fn saved(&self, s: &Joined, model: Option<&str>, effort: Option<&str>) -> Result<Value> {
        let id = format!("a-{}-{}", model.is_some(), effort.unwrap_or("none"));
        let body = json!({"id":id,"revision":1,"slug":id,"archived":false,"name":id,"runtime":self.provider,
            "backend":self.provider,"account_id":format!("of-{}", self.provider),"model":model,"effort":effort,
            "allow_session_override":true});
        s.db.write_with(|tx| {
            tx.execute(
                "INSERT OR REPLACE INTO service_agents VALUES('me',?,?,?)",
                (&id, &id, serde_json::to_vec(&body)?),
            )?;
            Ok(())
        })?;
        Ok(json!({"id":id,"revision":1}))
    }
}

fn change(more: &Value) -> Result<Handoff> {
    let mut all = json!({"session":"n-codex"});
    for (name, value) in more.as_object().unwrap() {
        all[name] = value.clone();
    }
    Ok(serde_json::from_value(all)?)
}

fn order() -> Order {
    Order::helping("n-codex".into(), "mcp:one")
}

/// The person stages the change, and `by` sends it: a session or the person.
async fn sent(s: &Joined, p: &Persons, more: &Value, by: Option<Order>) -> Result<String> {
    let now = s
        .hand_over(change(&json!({"action":"read"}))?, None)
        .await?;
    let stage = change(
        &json!({"action":"stage","revision":now.revision,"sources":["n-codex"],
        "target":p.target(more)?,"machine":"node"}),
    )?;
    let staged = s.hand_over(stage, None).await?;
    let send = change(&json!({"action":"send","revision":staged.revision,
        "operation":format!("go-{}", staged.revision),"text":"go on"}))?;
    Ok(code(s.hand_over(send, by).await))
}

#[tokio::test]
async fn a_session_never_sends_what_a_person_staged_for_himself() -> Result<()> {
    for p in Persons::all() {
        let (_dir, s) = lab()?;
        tick(&s, "codex", &["codex", "claude-code"], true)?;
        for staged in [
            p.named(),
            json!({"agent":p.saved(&s, Some(p.model), p.effort)?}),
        ] {
            assert_eq!(
                sent(&s, &p, &staged, Some(order())).await?,
                p.code,
                "{staged}"
            );
            // Sent by the person, it goes on to the provider, which is not here.
            let person = sent(&s, &p, &staged, None).await?;
            assert!(person.contains("plugin unavailable"), "{staged}: {person}");
        }
        let usual = match p.provider {
            "codex" => json!({"model":p.model,"effort":"high"}),
            _ => json!({"model":"opus"}),
        };
        for staged in [usual, json!({"agent":p.saved(&s, None, None)?})] {
            let said = sent(&s, &p, &staged, Some(order())).await?;
            assert!(said.contains("plugin unavailable"), "{staged}: {said}");
        }
    }
    Ok(())
}

/// The model and the effort can come from different places.
#[tokio::test]
async fn a_half_named_choice_takes_the_rest_from_its_agent_or_source() -> Result<()> {
    let (_dir, s) = lab()?;
    let high = json!({"model":ASTRA.model,"reasoning_effort":"max"});
    s.db.write_with(|tx| super::super::options::create(tx, "n-high", high.as_object().unwrap()))?;
    let agent = ASTRA.saved(&s, Some(ASTRA.model), None)?;
    for (source, more, refused) in [
        ("n-codex", json!({"effort":"max"}), true),
        ("n-high", json!({"model":"gpt-6.3-astra"}), true),
        ("n-high", json!({"agent":agent}), true),
        ("n-codex", json!({"agent":agent,"effort":"ultra"}), true),
        ("n-codex", json!({"agent":agent}), false),
        ("n-high", json!({"effort":"high"}), false),
        ("n-high", json!({"model":"gpt-6.3-sol"}), false),
        ("n-high", json!({"inherit":false}), false),
    ] {
        let wish = Fork {
            tag: ForkTag::Fork,
            operation: "mcp:one".into(),
            session: "n-copy".into(),
            source: source.into(),
            message: None,
            target: Some(ASTRA.target(&more)?),
        };
        let said = code(s.copy_now(wish, &order()).await);
        assert_eq!(said == ASTRA.code, refused, "{source} {more}: {said}");
        assert!(refused || said.contains("plugin unavailable"), "{said}");
    }
    Ok(())
}

/// Every road on which a session begins another one. A new road ends in
/// `accept_all` or in the first worker, which are rows here too.
#[tokio::test]
async fn every_road_asks_for_the_model() -> Result<()> {
    for p in Persons::all() {
        every_road(&p).await?;
    }
    Ok(())
}

async fn every_road(p: &Persons) -> Result<()> {
    let (_dir, s) = lab()?;
    tick(&s, "codex", &["codex", "claude-code"], true)?;
    let mut runs = json!({"model":p.model});
    if let Some(effort) = p.effort {
        runs["reasoning_effort"] = json!(effort);
    }
    s.db.write_with(|tx| super::super::options::create(tx, p.source, runs.as_object().unwrap()))?;
    let agent = p.saved(&s, Some(p.model), p.effort)?;
    let named = p.named();
    let by_agent = json!({"agent":agent});
    let wanted = |delegation| Wanted {
        agent: Some(agent["id"].as_str().unwrap().into()),
        project: Some("demo".into()),
        machine: Some("node".into()),
        first: Some("work".into()),
        delegation,
        ..Wanted::default()
    };
    let task = serde_json::from_value(
        json!({"planner":"n-codex","provider":p.provider,"launch":null,"goal":null}),
    )?;
    let copy = |source: &str, target: Option<ForkTarget>| Fork {
        tag: ForkTag::Fork,
        operation: "mcp:one".into(),
        session: "n-copy".into(),
        source: source.into(),
        message: None,
        target,
    };
    let options = Options {
        model: Some(p.model.into()),
        effort: p.effort.map(Into::into),
    };
    let member = s.members[&format!("of-{}", p.provider)].1.clone();
    let caller = Principal::Agent("n-codex".into());
    let mut bare = create(p.provider);
    let mut of_agent = create(p.provider);
    if let (Request::Create(bare), Request::Create(of_agent)) = (&mut bare, &mut of_agent) {
        bare.model = Some(p.model.into());
        bare.effort = p.effort.map(Into::into);
        of_agent.agent = Some(serde_json::from_value(agent.clone())?);
    }
    let waiting = || {
        s.db.write_with(|tx| {
            tx.execute(
                "INSERT OR REPLACE INTO service_ops(session,id,principal) VALUES(?,?,?)",
                (p.source, command("one"), serde_json::to_vec(&caller)?),
            )?;
            let reg = Joined::registration_in(tx, p.source)?.unwrap();
            let said = member.refuses_first_start(tx, p.source, &reg)?;
            Ok(said.map_or("ready", |no| no.0).to_owned())
        })
    };
    let roads = [
        (
            "create",
            code(s.prepare_session("n-codex", "mcp:one", &wanted(None))),
        ),
        (
            "delegate",
            code(s.prepare_session("n-codex", "mcp:one", &wanted(Some(task)))),
        ),
        (
            "copy with a model",
            code(s.native_copy(p.source, "mcp:one", (Some("m".into()), false), &options)),
        ),
        (
            "copy",
            code(s.copy_now(copy(p.source, None), &order()).await),
        ),
        (
            "linked copy",
            code(
                s.copy_now(copy(p.source, Some(p.target(&json!({}))?)), &order())
                    .await,
            ),
        ),
        (
            "linked copy with a model",
            code(
                s.copy_now(copy("n-codex", Some(p.target(&named)?)), &order())
                    .await,
            ),
        ),
        (
            "linked copy with an agent",
            code(
                s.copy_now(copy("n-codex", Some(p.target(&by_agent)?)), &order())
                    .await,
            ),
        ),
        ("send", sent(&s, p, &named, Some(order())).await?),
        (
            "send with an agent",
            sent(&s, p, &by_agent, Some(order())).await?,
        ),
        (
            "the store",
            code(
                member
                    .accept_all(caller.clone(), &bare, None, None, None, None)
                    .await,
            ),
        ),
        (
            "the store, for a person",
            code(
                member
                    .accept_all(
                        Principal::Person("me".into()),
                        &of_agent,
                        None,
                        None,
                        None,
                        Some(order()),
                    )
                    .await,
            ),
        ),
        ("the first worker", waiting()?),
    ];
    for (road, said) in roads {
        assert_eq!(said, p.code, "{} {road}", p.provider);
    }
    // What the person chose for the waiting session stands.
    let chosen = SetOption {
        tag: SetOptionTag::SetOption,
        operation: "o".into(),
        session: p.source.into(),
        option: p.effort.map_or("model", |_| "effort").into(),
        value: json!(p.effort.unwrap_or(p.model)),
    };
    let options = member.clone().with_options(true);
    options.store_option(&Principal::Person("me".into()), &chosen)?;
    assert_eq!(waiting()?, "ready");
    // A linked copy that takes nothing from its source is not on its model.
    let fresh = p.target(&json!({"inherit":false}))?;
    let said = code(s.copy_now(copy(p.source, Some(fresh)), &order()).await);
    assert!(said.contains("plugin unavailable"), "{said}");
    Ok(())
}

#[test]
fn a_session_cannot_say_model_to_claude() -> Result<()> {
    let (_dir, s) = lab()?;
    let (claude, codex) = (s.registration("n-claude")?, s.registration("n-codex")?);
    for text in ["/model fable", " / Model claude-fable-5-2[1m]", "/model"] {
        let prompt = Request::Prompt(Prompt {
            tag: PromptTag::Prompt,
            operation: "p".into(),
            session: "n-claude".into(),
            text: text.into(),
            content: None,
            after_stop: None,
            front: None,
            wrap: None,
            draft: None,
            held: None,
            own_holds: None,
            pause_mark: None,
        });
        let said = code(s.check_command(&claude, &prompt, false));
        assert!(said.contains("only a person"), "{said}");
        s.check_command(&claude, &prompt, true)?;
        s.check_command(&codex, &prompt, false)?;
    }
    s.check_agent_text(&claude, "explain /model fable")
}
