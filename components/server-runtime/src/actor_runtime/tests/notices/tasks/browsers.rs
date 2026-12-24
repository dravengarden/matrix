//! The same requests to `task:<browser>` and to the main Store.
use super::*;
use crate::server::task_actor::browsers::{Answer, Change, Command, Folder, Request};
use crate::store::standalone_browsers::{
    Mutated, NewBrowser, StandaloneBrowser as Browser, Update,
};
use crate::store::tasks::browsers as rows;

const URL: Option<&str> = Some("https://example.com/");

pub(crate) async fn ask(host: &Host, op: &str, id: &str, command: Command) -> Result<Answer> {
    let actor = format!("task:{id}");
    let turn = Turn {
        component: Some("tasks"),
        input: json!(task_actor::Command::Browser(command)),
        ..request(host.ledger().epoch(), &actor, op, 0)
    };
    let reply = host.turn_reply(&turn, None).await?.reply;
    match serde_json::from_value(reply.context("no reply")?)? {
        task_actor::Reply::Browser(answer) => Ok(answer),
        other => anyhow::bail!("{other:?}"),
    }
}

async fn ask_as(host: &Host, op: usize, id: &str, owner: &str, change: Change) -> Result<Answer> {
    let owner = owner.into();
    ask(host, &format!("op/{op}"), id, Command { owner, change }).await
}

/// Times of the clock, and the ID made from one, differ between both sides.
pub(super) fn without_clock(mut browser: Browser) -> Browser {
    browser.created_ms = 0;
    browser.start_navigation_ms = browser.start_navigation_ms.map(|_| 0);
    browser.deleting_ms = browser.deleting_ms.map(|_| 0);
    browser.revoke_operation_id = browser.revoke_operation_id.map(|_| "revoke".into());
    browser
}

fn same(main: Mutated, actor: Answer, case: &str) {
    let read = |value: Value| without_clock(serde_json::from_value(value).unwrap());
    match (main, actor) {
        (Mutated::Done(main), Answer::Done(actor)) => {
            assert_eq!(read(main), read(actor), "{case}");
        }
        (Mutated::Refused(main), Answer::Refused(actor)) => assert_eq!(main, actor, "{case}"),
        (Mutated::Conflict(main), Answer::Conflict(actor)) => {
            assert_eq!(without_clock(main), without_clock(*actor), "{case}");
        }
        (main, actor) => panic!("{case}: {main:?} and {actor:?}"),
    }
}

#[derive(Default)]
struct Reached(BTreeSet<String>);

impl Reached {
    fn see(&mut self, answer: &Answer) {
        self.0.insert(match answer {
            Answer::Done(_) => "done".into(),
            Answer::Refused(code) => code.clone(),
            Answer::Conflict(_) => "conflict".into(),
            Answer::Claimed(first) => format!("claimed {first}"),
            Answer::Pending(_) => "pending".into(),
        });
    }
}

/// The owner's requests, in the main Store and in the actor.
async fn requested(
    store: &Store,
    host: &Host,
    rng: &mut StdRng,
    step: usize,
    (id, owner): (&str, &str),
) -> Result<Answer> {
    let operation = format!("o{}", rng.gen_range(0..60));
    let hash = if rng.gen_bool(0.7) { "h" } else { "other" };
    let request = Request {
        operation: operation.clone(),
        hash: hash.into(),
    };
    let known = store.standalone_browser(owner, id).await?;
    let now = chrono::Utc::now().timestamp_millis();
    let by = (operation.as_str(), hash);
    let revision = known.as_ref().map_or(1, |browser| browser.revision);
    let revision = revision + u64::from(rng.gen_bool(0.1));
    let kind = if known.is_none() && rng.gen_bool(0.9) {
        0
    } else {
        rng.gen_range(1..5)
    };
    let (main, change) = match kind {
        0 => {
            let new = NewBrowser {
                browser_id: id.into(),
                label: format!("b{step}"),
                machine_id: "host-b".into(),
                instance_id: "i".into(),
                start_url: URL.filter(|_| rng.gen_bool(0.7)).map(Into::into),
                folder_id: None,
                position: 1,
            };
            let change = Change::Create {
                request,
                label: new.label.clone(),
                machine: new.machine_id.clone(),
                instance: new.instance_id.clone(),
                start_url: new.start_url.clone(),
                folder: None,
                position: 1,
            };
            let main = store.create_standalone_browser(owner, by, &new, now);
            (main.await?, change)
        }
        1 => {
            let delete = store.begin_standalone_browser_delete(owner, by, (id, revision), now);
            (delete.await?, Change::Delete { request, revision })
        }
        _ => {
            let folder = [None, Some(None), Some(Some("f".to_owned()))];
            let update = Update {
                label: rng.gen_bool(0.5).then(|| format!("l{step}")),
                folder_id: folder[rng.gen_range(0..3)].clone(),
                position: rng.gen_bool(0.5).then_some(step as i64),
            };
            let change = Change::Update {
                request,
                revision,
                label: update.label.clone(),
                folder: update.folder_id.clone().map(|id| Folder { id }),
                position: update.position,
            };
            let main = store.update_standalone_browser(owner, by, (id, revision), &update, now);
            (main.await?, change)
        }
    };
    let actor = ask_as(host, step, id, owner, change).await?;
    same(main, actor.clone(), &format!("{step} {id}"));
    Ok(actor)
}

/// What the host says before and after it asks the Machine.
async fn confirmed(
    store: &Store,
    host: &Host,
    rng: &mut StdRng,
    step: usize,
    (id, owner): (&str, &str),
) -> Result<Answer> {
    let known = store.standalone_browser(owner, id).await?;
    let request = format!("r{}", rng.gen_range(0..2));
    let revision = step as u64;
    let case = format!("{step} {id}");
    let missing = |answer: &Answer| *answer == Answer::Refused("browser_not_found".into());
    match rng.gen_range(0..5) {
        0 => {
            let reset = (request.as_str(), revision);
            let main = store.begin_standalone_browser_reset(owner, id, reset);
            let main = main.await?;
            let change = Change::Reset {
                request,
                profile_revision: revision,
            };
            let actor = ask_as(host, step, id, owner, change).await?;
            match (main, &actor) {
                (Ok(main), Answer::Pending(actor)) => {
                    assert_eq!(
                        without_clock(main),
                        without_clock((**actor).clone()),
                        "{case}"
                    );
                }
                (Err(main), Answer::Refused(actor)) => assert_eq!(main, actor, "{case}"),
                other => panic!("{case}: {other:?}"),
            }
            Ok(actor)
        }
        1 => {
            let profile_revision = rng.gen_bool(0.5).then_some(revision);
            let main = store.settle_standalone_browser_reset(owner, id, &request, profile_revision);
            main.await?;
            let change = Change::ResetSettled {
                request,
                profile_revision,
            };
            ask_as(host, step, id, owner, change).await
        }
        2 => {
            let main = store.record_standalone_profile_revision(owner, id, revision);
            main.await?;
            ask_as(host, step, id, owner, Change::Profile { revision }).await
        }
        3 => {
            let first = store
                .claim_standalone_start_navigation(owner, id, 5)
                .await?;
            let actor = ask_as(host, step, id, owner, Change::ClaimStart).await?;
            assert!(
                actor == Answer::Claimed(first) || (missing(&actor) && !first),
                "{case}"
            );
            Ok(actor)
        }
        _ => {
            // Each side made its own ID for the deletion.
            let of = |browser: Option<Browser>| browser.and_then(|one| one.revoke_operation_id);
            let own = host.ledger().read(|db| rows::one(db, owner, id))?;
            let (main, own) = (of(known), of(own));
            let wrong = rng.gen_bool(0.2);
            let pick = |id: Option<String>| id.filter(|_| !wrong).unwrap_or("wrong".into());
            let revoke = pick(main);
            let gone = store.finish_standalone_browser_delete(owner, id, &revoke);
            let gone = gone.await?;
            let change = Change::Deleted {
                revoke_operation: pick(own),
            };
            let actor = ask_as(host, step, id, owner, change).await?;
            assert!(
                actor == Answer::Claimed(gone) || (missing(&actor) && !gone),
                "{case}"
            );
            Ok(actor)
        }
    }
}

#[tokio::test]
async fn a_browser_does_what_it_does_today() -> Result<()> {
    let mut reached = Reached::default();
    for seed in 0..8 {
        let mut rng = StdRng::seed_from_u64(seed);
        let (main, ledger) = (tempdir()?, tempdir()?);
        let store = main_store(main.path()).await?;
        let mut host = tasks_home(ledger.path()).await?;
        for step in 0..150 {
            let id = format!("brw-{:06}", rng.gen_range(0..11));
            // Nobody but its owner finds it.
            let owner = if rng.gen_bool(0.95) { "owner" } else { "other" };
            let owned = store.standalone_browser("owner", &id).await?.is_some();
            let is = (id.as_str(), owner);
            let answer = if owner == "owner" && (!owned || rng.gen_bool(0.5)) {
                requested(&store, &host, &mut rng, step, is).await?
            } else {
                confirmed(&store, &host, &mut rng, step, is).await?
            };
            reached.see(&answer);
            if rng.gen_bool(0.05) {
                host.shutdown().await?;
                drop(host);
                host = tasks_home(ledger.path()).await?;
            }
            let main = store.standalone_browser("owner", &id).await?;
            let actor = host.ledger().read(|db| rows::one(db, "owner", &id))?;
            assert_eq!(
                actor.map(without_clock),
                main.map(without_clock),
                "seed {seed} {step} {id}"
            );
        }
        host.shutdown().await?;
    }
    let all = [
        "browser_busy",
        "browser_deleting",
        "browser_limit",
        "browser_not_found",
        "claimed false",
        "claimed true",
        "conflict",
        "done",
        "operation_reused",
        "pending",
    ];
    assert_eq!(reached.0.iter().collect::<Vec<_>>(), all);
    Ok(())
}
