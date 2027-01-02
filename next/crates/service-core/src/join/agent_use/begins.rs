//! No road on which a session begins another one passes by what its owner
//! ticked for agents.
use super::super::control::{
    copies::Options,
    create::{No, Wanted},
};
use super::*;
use crate::generated::{Create, CreateTag, Fork, ForkTag, ForkTarget, Prompt, PromptTag, Request};
use crate::join::ProviderKind;
use crate::join::project::Project;
use serde_json::json;
use std::{collections::BTreeMap, sync::Arc};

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
            .with_own_subscription(cfg!(feature = "claude-open") && provider == "claude-code");
        Arc::make_mut(&mut service.provider_kinds).insert("c".into(), ProviderKind::Claude);
        (scope, (provider.to_owned(), service))
    });
    let mut root = Joined::new(db.clone(), Arc::default(), "of-codex".into())
        .directory(BTreeMap::from(members));
    Arc::make_mut(&mut root.provider_kinds).insert("c".into(), ProviderKind::Claude);
    db.write_with(|tx| {
        for (session, provider, digest) in [
            ("n-codex", "codex", "d"),
            ("n-grok", "grok", "g"),
            ("n-claude", "claude-code", "c"),
        ] {
            let reg = json!({"owner":{"Person":"me"},"provider":provider,"digest":digest,"creation":"one"});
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

#[test]
fn no_session_switches_claude_to_fable() -> Result<()> {
    let (_dir, s) = lab()?;
    const FABLE: &str = "fable_explicit_user_request_required";
    s.db.write_with(|tx| {
        let model = json!({"model":"claude-fable-5-2[1m]"});
        super::super::options::create(tx, "n-claude", model.as_object().unwrap())
    })?;
    // The copy of a session on Fable keeps the model unless another is named.
    let copy = |model: Option<&str>| Fork {
        tag: ForkTag::Fork,
        operation: "two".into(),
        session: "n-copy".into(),
        source: "n-claude".into(),
        message: None,
        target: model.map(|model| ForkTarget {
            agent: None,
            before: None,
            provider: None,
            account: None,
            project: None,
            linked: None,
            inherit: None,
            model: Some(model.into()),
            effort: None,
        }),
    };
    assert_eq!(
        code(s.copies_allowed_model(&copy(None), "claude-code")),
        FABLE
    );
    assert_eq!(
        code(s.copies_allowed_model(&copy(Some("opus")), "claude-code")),
        "ready"
    );
    assert_eq!(code(s.copies_allowed_model(&copy(None), "codex")), "ready");
    let options = Options {
        model: Some("claude-fable-5-2[1m]".into()),
        effort: None,
    };
    let named = s.native_copy("n-claude", "mcp:two", (Some("m".into()), false), &options);
    assert_eq!(code(named), FABLE);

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
