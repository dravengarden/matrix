use super::*;
use account_authority::By;

fn prompt() -> Value {
    json!({"tag":"prompt","session":"n-a","operation":"two","text":"next"})
}

fn sender(db: &Journal, id: &str) -> Result<Value> {
    let bytes: Vec<u8> = db.read_with(|tx| {
        Ok(tx.query_row(
            "SELECT principal FROM service_ops WHERE session='n-a' AND id=?",
            [format!("command:{id}")],
            |r| r.get(0),
        )?)
    })?;
    Ok(serde_json::from_slice(&bytes)?)
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn c5_pending_prompt_keeps_its_person_across_restart() -> Result<()> {
    let (root, db, s) = setup().await?;
    let id = running(&db, &s, agent()).await?;
    assert!(
        s.execute(person(), serde_json::from_value(prompt())?)
            .await
            .is_err()
    );
    assert!(db.item("session:n-a", "command:two")?.is_none());
    let s = s.with_person_prompts();
    for subject in ["", "  "] {
        assert!(
            s.execute(
                Caller::Person {
                    subject: subject.into()
                },
                serde_json::from_value(prompt())?
            )
            .await
            .is_err()
        );
    }
    call(&s, prompt()).await?;
    call(&s, prompt()).await?;
    assert!(
        s.execute(agent(), serde_json::from_value(prompt())?)
            .await
            .is_err()
    );
    let different = Caller::Person {
        subject: "second".into(),
    };
    assert!(
        s.execute(different, serde_json::from_value(prompt())?)
            .await
            .is_err()
    );
    assert_eq!(sender(&db, "one")?, json!({"Agent":"other"}));
    assert_eq!(sender(&db, "two")?, json!({"Person":"reader"}));
    assert_eq!(history(&s).await?["items"][1]["text"], "next");
    drop(s);
    drop(db);
    let db = Journal::open(&root.path().join("db"), &root.path().join("witness"))?;
    let s = fixture_service(db.clone(), catalog().await?, "fixture".into());
    receive(
        &db,
        2,
        &event(
            1,
            json!({"event":"turn_ended","turn_id":id,"stop_reason":"end_turn"}),
        ),
    )?;
    s.follow("n-a", "w", 6).await?;
    let write = fixture_claim(&db, &s, "n-a")?;
    assert_eq!(write.by(), By::Person);
    assert!(matches!(&write.request().action, machine_link::Action::Prompt(t) if t == "next"));
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn c5_person_reads_and_stops_child() -> Result<()> {
    let (_root, db, s) = setup().await?;
    running(&db, &s, agent()).await?;
    assert_eq!(history(&s).await?["items"][0]["text"], "first");
    call(
        &s,
        json!({"tag":"stop","session":"n-a","operation":"halt","prompt":"one"}),
    )
    .await?;
    assert_eq!(sender(&db, "halt")?, json!({"Person":"reader"}));
    let stop = fixture_claim(&db, &s, "n-a")?;
    assert!(matches!(
        stop.request().action,
        machine_link::Action::Cancel
    ));
    assert_eq!(stop.by(), By::Person);
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn c5_foreign_agent_cannot_write_read_or_stop() -> Result<()> {
    for owner in [
        person(),
        Caller::AgentSession {
            session: "parent".into(),
        },
    ] {
        let (_root, db, s) = setup().await?;
        let s = s.with_person_prompts();
        running(&db, &s, owner).await?;
        for req in [
            prompt(),
            json!({"tag":"history","session":"n-a"}),
            json!({"tag":"stop","session":"n-a","operation":"halt","prompt":"one"}),
        ] {
            assert!(
                s.execute(agent(), serde_json::from_value(req)?)
                    .await
                    .is_err()
            );
        }
        assert!(db.item("session:n-a", "command:two")?.is_none());
        assert!(db.item("session:n-a", "command:halt")?.is_none());
        assert!(s.reserve("n-a")?.is_none());
    }
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn c5_immediate_prompt_checks_native_sender_again_at_reservation() -> Result<()> {
    let (_root, db, s) = setup().await?;
    let s = s.with_person_prompts();
    let id = running(&db, &s, agent()).await?;
    receive(
        &db,
        2,
        &event(
            1,
            json!({"event":"turn_ended","turn_id":id,"stop_reason":"end_turn"}),
        ),
    )?;
    s.follow("n-a", "w", 5).await?;
    call(&s, prompt()).await?;
    assert_eq!(
        s.reserve("n-a")?.expect("immediate prompt").by(),
        By::Person
    );
    // The Pack's person label alone cannot grant a person's admission.
    db.write_with(|tx| {
        tx.execute(
            "UPDATE service_ops SET principal=? WHERE session='n-a' AND id='command:two'",
            [serde_json::to_vec(&json!({"Agent":"other"}))?],
        )?;
        Ok(())
    })?;
    assert!(s.reserve("n-a").is_err());
    Ok(())
}
