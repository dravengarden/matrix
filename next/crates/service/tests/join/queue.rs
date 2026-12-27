use super::*;
use machine_link::Action;

fn prompt(id: &str) -> Value {
    json!({"tag":"prompt","session":"n-a","operation":id,"text":id})
}
fn withdraw(id: &str) -> Value {
    json!({"tag":"withdraw","session":"n-a","operation":"remove","prompt":id})
}
fn replace(id: &str, text: &str) -> Value {
    json!({"tag":"replace","session":"n-a","operation":"edit","prompt":id,"text":text})
}
fn reorder(expected: &[&str], prompts: &[&str]) -> Value {
    json!({"tag":"reorder","session":"n-a","operation":"move","expected":expected,"prompts":prompts})
}
async fn finish(db: &Journal, s: &Joined, id: &str) -> Result<()> {
    receive(
        db,
        2,
        &event(
            1,
            json!({"event":"turn_ended","turn_id":id,"stop_reason":"end_turn"}),
        ),
    )?;
    s.follow("n-a", "w", 4).await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn withdraw_preserves_last_text_and_receipt() -> Result<()> {
    let (dir, db, s) = setup().await?;
    let id = running(&db, &s, person()).await?;
    call(&s, prompt("two")).await?;
    let edit = replace("two", "changed");
    let original = call(&s, edit.clone()).await?;
    let remove = withdraw("two");
    let receipt = call(&s, remove.clone()).await?;
    drop(s);
    drop(db);
    let db = Journal::open(&dir.path().join("db"), &dir.path().join("witness"))?;
    let s = fixture_service(db.clone(), catalog().await?, "fixture".into());
    assert_eq!(call(&s, edit).await?, original);
    assert_eq!(call(&s, remove).await?, receipt);
    assert_eq!(post(&s, replace("two", "different")).await?.0, 409);
    call(&s, prompt("two")).await?;
    let page = history(&s).await?;
    assert_eq!(page["items"].as_array().unwrap().len(), 2);
    assert_eq!(page["items"][1]["text"], "changed");
    assert_eq!(page["items"][1]["state"]["tag"], "kept");
    assert_eq!(page["queue"]["prompts"], json!([]));
    let lookup = call(
        &s,
        json!({"tag":"lookup","session":"n-a","operation":"remove"}),
    )
    .await?;
    assert_eq!(lookup["record"]["items"][0], page["items"][1]);
    finish(&db, &s, &id).await?;
    assert!(s.reserve("n-a")?.is_none());
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn reorder_and_replace_win_before_dispatch() -> Result<()> {
    let (_dir, db, s) = setup().await?;
    let id = running(&db, &s, person()).await?;
    for p in ["two", "three"] {
        call(&s, prompt(p)).await?;
    }
    let order = ["two", "three"];
    let rev = ["three", "two"];
    for bad in [
        reorder(&rev, &order),
        reorder(&order, &["two", "two"]),
        reorder(&order, &["one", "three"]),
        reorder(&order, &["two"]),
    ] {
        assert_eq!(post(&s, bad).await?.0, 409);
    }
    let q = reorder(&order, &rev);
    let receipt = call(&s, q.clone()).await?;
    call(&s, replace("three", "new text")).await?;
    assert_eq!(history(&s).await?["queue"]["prompts"], json!(rev));
    finish(&db, &s, &id).await?;
    assert_eq!(call(&s, q).await?, receipt);
    assert!(fixture_claim(&db, &s, "n-a")?.request().action == Action::Prompt("new text".into()));
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn dispatch_wins_before_withdraw_and_replace() -> Result<()> {
    let (_dir, db, s) = setup().await?;
    let id = running(&db, &s, person()).await?;
    call(&s, prompt("two")).await?;
    finish(&db, &s, &id).await?;
    let send = s.reserve("n-a")?.unwrap();
    for q in [
        withdraw("two"),
        replace("two", "late"),
        reorder(&["two"], &["two"]),
    ] {
        assert_eq!(post(&s, q).await?.0, 409);
    }
    assert!(fixture_claim(&db, &s, "n-a")?.request() == send.request());
    assert_eq!(post(&s, withdraw("two")).await?.0, 409);
    assert_eq!(history(&s).await?["items"][1]["text"], "two");
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn only_people_can_edit_and_unclaimed_first_can_be_removed() -> Result<()> {
    let (_dir, db, s) = setup().await?;
    s.execute(agent(), serde_json::from_value(create())?)
        .await
        .unwrap();
    for q in [
        withdraw("one"),
        replace("one", "late"),
        reorder(&["one"], &["one"]),
    ] {
        assert!(
            s.execute(agent(), serde_json::from_value(q)?)
                .await
                .is_err()
        );
    }
    call(&s, withdraw("one")).await?;
    assert_eq!(history(&s).await?["items"][0]["state"]["tag"], "kept");
    let a = fixture_claim(&db, &s, "n-a")?;
    assert!(a.request().action == Action::Start);
    s.record_result(
        &a.request().attempt,
        &Outcome::Written(a::Written {
            tag: a::WrittenTag::Written,
        }),
    )?;
    s.step("n-a", 2).await?;
    assert!(s.reserve("n-a")?.is_none());
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn withdrawal_racing_an_incoming_turn_end_has_one_winner() -> Result<()> {
    let (_dir, db, s) = setup().await?;
    let id = running(&db, &s, person()).await?;
    call(&s, prompt("two")).await?;
    let (answer, ended) = tokio::join!(post(&s, withdraw("two")), finish(&db, &s, &id));
    ended?;
    let status = answer?.0;
    let page = history(&s).await?;
    if status.is_success() {
        assert!(s.reserve("n-a")?.is_none());
        assert_eq!(page["items"][1]["state"]["tag"], "kept");
    } else {
        assert_eq!(status, 409);
        assert!(fixture_claim(&db, &s, "n-a")?.request().action == Action::Prompt("two".into()));
        assert_ne!(page["items"][1]["state"]["tag"], "kept");
    }
    Ok(())
}

#[tokio::test]
async fn fixture_keeps_history_in_receipt_order_when_queue_changes() -> Result<()> {
    use service::fake::{Fake, Fixture};
    let fake = Fake::new("fixture".into(), Fixture::Normal);
    for body in [
        create(),
        prompt("two"),
        prompt("three"),
        prompt("four"),
        reorder(&["two", "three", "four"], &["four", "three", "two"]),
        replace("three", "revised"),
        withdraw("two"),
    ] {
        fake.execute(person(), serde_json::from_value(body)?)
            .await
            .unwrap();
    }
    let mut active = withdraw("one");
    active["operation"] = json!("other");
    assert!(
        fake.execute(person(), serde_json::from_value(active)?)
            .await
            .is_err()
    );
    let history = json!({"tag":"history","session":"n-a"});
    let response = fake
        .execute(person(), serde_json::from_value(history)?)
        .await
        .unwrap();
    let page = serde_json::to_value(response)?;
    assert_eq!(page["queue"]["prompts"], json!(["four", "three"]));
    assert_eq!(page["items"][1]["state"]["tag"], "kept");
    assert_eq!(page["items"][2]["text"], "revised");
    Ok(())
}
