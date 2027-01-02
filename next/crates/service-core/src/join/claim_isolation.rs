use super::*;
use crate::join::{ProviderKind, SideRead, StartGate, automations, linked, side};
use serde_json::json;

fn request(action: Action) -> Request {
    Request {
        attempt: a::Attempt {
            attempt_id: "aside:n-a:1".into(),
            session: "n-a".into(),
            epoch: 1,
            number: 1,
        },
        action,
    }
}

fn fixture() -> Result<(tempfile::TempDir, Joined)> {
    let dir = tempfile::tempdir()?;
    let db = Journal::create(&dir.path().join("ledger"), &dir.path().join("stamp"))?;
    Joined::install_events(&db)?;
    db.write_with(|tx| {
        let reg = serde_json::to_vec(&json!({"owner":{"Person":"owner"},"provider":"codex","digest":"digest","creation":"one"}))?;
        tx.execute("INSERT INTO service_sessions VALUES('n-a',?1),('n-b',?1)",[reg])?;
        Ok(())
    })?;
    Ok((
        dir,
        Joined::new(db, Arc::default(), "one".into())
            .with_provider_kinds([("digest".into(), ProviderKind::Codex)])
            .with_admission(|_| StartGate::Open),
    ))
}

#[test]
fn side_question_held_between_selection_and_send() -> Result<()> {
    let (_dir, svc) = fixture()?;
    let req = request(Action::Aside {
        worker: "w".into(),
        question: "keep me".into(),
        history: vec![],
    });
    svc.db.write_with(|tx| {
        tx.execute("INSERT INTO side_questions VALUES('n-a','ask','one',1,'w','aside:n-a:1','keep me',1,'waiting',NULL)",[])?;
        Ok(())
    })?;
    assert!(svc.reservation_for(&req)?.is_some());
    let held = svc.with_admission(|_| StartGate::AccountHold);
    let error = held.reservation_for(&req).err().unwrap();
    assert!(matches!(storage(error), Error::Busy));
    held.db.write_with(|tx| {
        tx.execute("INSERT INTO service_trash VALUES('n-a',1)", [])?;
        assert!(matches!(
            storage(side::claim(tx, &req).unwrap_err()),
            Error::Busy
        ));
        tx.execute("DELETE FROM service_trash WHERE session='n-a'", [])?;
        side::refused(tx, &req.attempt.attempt_id)
    })?;
    let reply = held.side_read(
        &SideRead {
            session: "n-a".into(),
            operation: Some("ask".into()),
        },
        None,
    )?;
    assert_eq!(reply.question.as_deref(), Some("keep me"));
    assert!(matches!(reply.state, crate::join::SideState::Refused));
    Ok(())
}

#[test]
fn linked_source_trashed_at_claim() -> Result<()> {
    let (_dir, svc) = fixture()?;
    svc.db.write_with(|tx| {
        tx.execute("INSERT INTO service_links VALUES('n-a','n-b',0,NULL)", [])?;
        let mut text = "original".to_owned();
        linked::attach(tx, "n-a", &mut text)?;
        tx.execute("INSERT INTO service_trash VALUES('n-b',1)", [])?;
        let req = request(Action::Prompt(machine_link::Prompt::Text(text)));
        let error = linked::claim(tx, &req, ac::By::Person).unwrap_err();
        assert!(matches!(storage(error), Error::Busy));
        let mut fresh = "original".to_owned();
        linked::attach(tx, "n-a", &mut fresh)?;
        assert!(fresh.contains("\"recent_reply\":null") && fresh.ends_with("original"));
        Ok(())
    })
}

/// A conversation that began fresh opens with words of its own. They must not
/// stand before the links, or the message of the person is never claimed.
#[test]
fn links_go_first_in_a_renewed_conversation() -> Result<()> {
    let (_dir, svc) = fixture()?;
    svc.db.write_with(|tx| {
        crate::join::renewal::install(tx)?;
        tx.execute_batch(
            "INSERT INTO service_links VALUES('n-a','n-b',0,NULL);
             INSERT INTO service_cache_boundaries VALUES('n-a',5,1,1,1,'what was before; ');",
        )?;
        let person = serde_json::to_vec(&crate::join::Principal::Person("owner".into()))?;
        tx.execute(
            "INSERT INTO service_ops VALUES('n-a','command:m',?,NULL)",
            [person],
        )?;
        Ok(())
    })?;
    let action = svc.prompt_action("n-a", "command:m", "go on", None)?;
    let machine_link::Action::Prompt(sent) = &action else {
        anyhow::bail!("no prompt")
    };
    assert!(sent.ends_with("what was before; go on"));
    svc.db
        .write_with(|tx| linked::claim(tx, &request(action), ac::By::Person))
}

#[test]
fn paused_automation_rejected_at_preview_and_claim() -> Result<()> {
    let (_dir, mut svc) = fixture()?;
    svc.offers.automations = true;
    let reg = serde_json::from_value(
        json!({"owner":{"Automation":{"run":"n-a","approver":"owner"}},"provider":"codex","digest":"digest","creation":"a","scope":"project/one/demo"}),
    )?;
    svc.db.write_with(|tx| {
        let plan = serde_json::to_vec(&json!({"title":"task","account":"one","project":"demo","machine":"local","text":"report","every_ms":3600000,"window_ms":0}))?;
        tx.execute("INSERT INTO automations(owner,id,title,revision,state,account,plan,every_ms,window_ms,binding) VALUES('owner','job','task',1,'active','one',?,3600000,0,'pin')",[&plan])?;
        tx.execute("INSERT INTO automation_runs(owner,id,session,title,account,revision,created,state,plan,binding) VALUES('owner','job','n-a','task','one',1,0,'starting',?,'pin')",[&plan])?;
        tx.execute("UPDATE automations SET state='paused'",[])?;
        Ok(())
    })?;
    let req = request(Action::Start);
    let error = svc
        .automation_input("n-a", &reg, "command:a", &req.action)
        .unwrap_err();
    assert!(matches!(storage(error), Error::Busy));
    let binding = Session {
        account: "one".into(),
        epoch: 1,
        worker: None,
        launch: machine_wire::StartSession {
            session_id: "n-a".into(),
            provider: "codex".into(),
            ..Default::default()
        },
    };
    let error = svc
        .db
        .write_with(|tx| automations::claim(&svc, tx, &req, ac::By::Program, &reg, &binding))
        .unwrap_err();
    assert!(matches!(storage(error), Error::Busy));
    Ok(())
}

/// The indexes of a claim name stored bytes. With another form a claim would
/// miss an open prompt and send a second one.
#[test]
fn the_indexes_name_what_is_stored() -> Result<()> {
    let db = rusqlite::Connection::open_in_memory()?;
    let outcome = serde_json::to_vec(&a::Outcome::Unknown(a::Unknown {
        tag: a::UnknownTag::Unknown,
    }))?;
    let action = serde_json::to_vec(&Action::Permission {
        answer: "a".into(),
        request: "q".into(),
        option: "yes".into(),
    })?;
    let cancel = serde_json::to_vec(&Action::Cancel)?;
    let found: (bool, bool, String, bool) = db.query_row(
        &format!("SELECT {OPEN},{ANSWERS},{QUESTION},cancel={CANCEL} FROM (SELECT ? outcome,? action,? cancel)"),
        (outcome, action, cancel),
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )?;
    assert_eq!(found, (true, true, "q".into(), true));
    Ok(())
}
