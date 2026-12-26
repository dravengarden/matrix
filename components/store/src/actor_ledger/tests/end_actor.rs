use super::*;

struct Marks;

impl CoreTables for Marks {
    const NAME: &'static str = "marks";
    const STEPS: &'static [&'static str] = &["CREATE TABLE core_marks_rows(id INTEGER) STRICT"];
}

fn end(home: &mut HomeWriter, revision: i64) -> Result<()> {
    home.core::<Marks, _>(|tx| {
        tx.execute("INSERT INTO core_marks_rows VALUES(1)", [])?;
        tx.end_actor("user", revision)
    })
}

/// One turn of `user`, with a wake and nothing else.
fn turn(home: &mut HomeWriter, op_id: &str, expected_revision: i64) -> Result<()> {
    let epoch = home.epoch()?;
    home.commit(&Transition {
        op_id,
        expected_revision,
        messages: &[],
        effects: &[],
        ..request(epoch)
    })?;
    Ok(())
}

#[test]
fn an_actor_ends_only_as_it_was_looked_at_and_never_comes_back() -> Result<()> {
    let dir = tempdir()?;
    let mut home = open(dir.path())?;
    home.install_core::<Marks>()?;
    assert!(end(&mut home, 0).is_err(), "there is none");
    turn(&mut home, "op", 0)?;
    // Another turn came between the look and the commit.
    turn(&mut home, "op-2", 1)?;
    assert!(end(&mut home, 1).is_err());
    assert_eq!(scalar(&home, "SELECT count(*) FROM core_marks_rows"), 0);
    assert_eq!(scalar(&home, "SELECT count(*) FROM deleted"), 0);

    end(&mut home, 2)?;
    let state: Vec<u8> = home
        .db
        .query_row("SELECT state FROM actors", [], |row| row.get(0))?;
    assert_eq!(state, br#"{"state":null}"#);
    assert!(end(&mut home, 2).is_err(), "once only");
    assert_eq!(scalar(&home, "SELECT count(*) FROM core_marks_rows"), 1);
    assert!(turn(&mut home, "op-3", 2).is_err());
    assert!(home.due_deliveries(now_ms(), 10)?.is_empty(), "its wakes");
    drop(home);
    let mut home = open(dir.path())?;
    assert!(turn(&mut home, "op-3", 2).is_err());
    assert_eq!(scalar(&home, "SELECT count(*) FROM deliveries"), 0);
    Ok(())
}

#[test]
fn an_actor_with_open_work_does_not_end() -> Result<()> {
    let delivery = |receipt: &str, recipient: &str, parked: i64| {
        format!(
            "INSERT INTO deliveries(epoch,kind,receipt,recipient,payload,at_ms,due_at_ms,parked)
             SELECT epoch,'message',{receipt},'{recipient}',x'',0,0,{parked} FROM home"
        )
    };
    let own = "(SELECT min(receipt) FROM log WHERE actor='user')";
    let other = "(SELECT min(receipt) FROM log WHERE actor<>'user')";
    for (open_work, why) in [
        (delivery(other, "user", 0), "a delivery to it"),
        (delivery(other, "user", 1), "a delivery to it"),
        (delivery(own, "next", 0), "a message from it"),
    ] {
        let dir = tempdir()?;
        let mut home = open(dir.path())?;
        home.install_core::<Marks>()?;
        turn(&mut home, "op", 0)?;
        home.db.execute_batch(
            "INSERT INTO actors VALUES('other','owner/session',1,x'');
             INSERT INTO log(actor,revision,state) VALUES('other',1,x'');",
        )?;
        home.db.execute_batch(&open_work)?;
        let error = end(&mut home, 1).unwrap_err().to_string();
        assert!(error.contains(why), "{error}");
        assert_eq!(scalar(&home, "SELECT count(*) FROM deleted"), 0);
        home.db
            .execute("DELETE FROM deliveries WHERE kind='message'", [])?;
        end(&mut home, 1)?;
    }
    Ok(())
}

/// Nothing of an effect is lost, and nothing is sent again.
#[test]
fn an_effect_without_a_result_keeps_its_actor() -> Result<()> {
    let dir = tempdir()?;
    let mut home = open(dir.path())?;
    home.install_core::<Marks>()?;
    let epoch = home.epoch()?;
    home.commit(&Transition {
        messages: &[],
        ..request(epoch)
    })?;
    assert!(end(&mut home, 1).is_err(), "not sent yet");
    let attempt = start(&mut home)?;
    home.mark_may_have_sent(&attempt)?;
    assert!(end(&mut home, 1).is_err(), "sent");
    drop(home);
    // The process died, so nobody knows. The actor has not heard of it.
    let mut home = open(dir.path())?;
    assert_eq!(
        scalar(&home, "SELECT execution='Abandoned' FROM effects"),
        1
    );
    let error = end(&mut home, 1).unwrap_err().to_string();
    assert!(error.contains("an effect without a result"), "{error}");
    home.db.execute_batch(
        "INSERT INTO effect_schedule(effect_id,reported) VALUES('send',1)
         ON CONFLICT(effect_id) DO UPDATE SET reported=1",
    )?;
    end(&mut home, 1)?;
    assert_eq!(scalar(&home, "SELECT length(payload) FROM effects"), 0);
    // A late result finds nobody.
    let reserved = budget(&home);
    let late = Attempt {
        home_epoch: home.epoch()?,
        ..attempt
    };
    assert!(home.start_attempt(&late).is_err());
    assert!(home.mark_may_have_sent(&late).is_err());
    assert!(home.complete(&late, EffectOutcome::Applied, 1).is_err());
    assert_eq!(budget(&home), reserved);
    Ok(())
}
