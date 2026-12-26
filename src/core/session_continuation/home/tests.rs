use super::*;
use crate::store::session_context_home::test_support::Fixture;
use serde_json::json;

fn at(here: &Here) -> At<'_> {
    At { here, owner: 1 }
}

#[tokio::test]
async fn renewal_joins_the_binding_commit_and_cannot_repeat_a_prompt() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let w = Fixture::open(dir.path())?;
    let before = w.turn(|here, tx| at(here).read(tx)).await?;
    let renewal = || Renewal {
        session: "s",
        cmid: "message",
        native: "thread",
        revision: 7,
        at_ms: 100,
        rollover: crate::context_rollover::Rollover {
            before: 10,
            idle_ms: 900,
            context_used: 80000,
            digest: Default::default(),
        },
    };
    let attempt = before.clone();
    let refused = w
        .turn(move |here, tx| {
            at(here).renew(tx, &attempt, &renewal(), |_, _, _| {
                anyhow::bail!("binding changed")
            })
        })
        .await;
    assert!(refused.is_err());
    let marker = w
        .turn(move |here, tx| {
            let at = at(here);
            assert_eq!(at.read(tx)?, before);
            let mut marker = None;
            at.renew(tx, &before, &renewal(), |_, expected, row| {
                assert_eq!(expected.revision, 7);
                marker = Some(row);
                Ok(())
            })?;
            Ok(marker.unwrap())
        })
        .await?;
    drop(w);
    let w = Fixture::open(dir.path())?;
    w.turn(move |here, tx| {
        let at = at(here);
        let mut renewal = renewal();
        let mut log = vec![marker];
        assert!(at.preamble(tx, &log, true)?.is_some());
        log.push(Envelope {
            session_id: "s".into(),
            seq: 11,
            cmid: None,
            event: crate::core::Event::Update {
                update: json!({"sessionUpdate":"agent_message_chunk"}),
            },
        });
        assert!(at.preamble(tx, &log, true)?.is_none());
        let current = at.read(tx)?;
        assert!(
            at.renew(tx, &current, &renewal, |_, _, _| panic!(
                "repeated boundary"
            ))
            .is_err()
        );
        session_rows::prompt_leaves(
            tx,
            session_rows::PromptKey {
                session: "s",
                generation: 1,
                epoch: 1,
            },
            &session_rows::NewPrompt {
                item: "item",
                cmid: Some("message"),
                origin: "{}",
                sender: "{}",
                effect_id: "effect",
            },
            100,
        )?;
        renewal.rollover.before = 12;
        assert!(
            at.renew(tx, &current, &renewal, |_, _, _| panic!(
                "repeated dispatch"
            ))
            .is_err()
        );
        assert_eq!(at.read(tx)?, current);
        Ok(())
    })
    .await
}

#[tokio::test]
async fn an_uncertain_context_delivery_has_no_dispatch_exception_after_restart() -> Result<()> {
    use crate::matrix_session_rules::session::Context as Gate;
    use crate::session_context::{Delivery, Injection};
    let dir = tempfile::tempdir()?;
    let w = Fixture::open(dir.path())?;
    w.turn(|here, tx| {
        let at = at(here);
        let rows = at.read(tx)?;
        let mut context = rows.context()?;
        context.injection = Some(Injection {
            cmid: "context-op".into(),
            sources: vec![],
            follows_first_prompt: true,
        });
        context.delivery = Some(Delivery {
            operation: "op".into(),
            session_id: "s".into(),
            state: "preparing".into(),
            ..Default::default()
        });
        at.change(tx, &rows, &context)?;
        assert_eq!(
            at.dispatch_context(tx, false, false)?,
            Gate::Held {
                except: Some("context-op".into())
            }
        );
        let rows = at.read(tx)?;
        context.delivery.as_mut().unwrap().state = "unknown".into();
        at.change(tx, &rows, &context)
    })
    .await?;
    drop(w);
    let w = Fixture::open(dir.path())?;
    w.turn(|here, tx| {
        let at = at(here);
        assert_eq!(
            at.dispatch_context(tx, false, false)?,
            Gate::Held { except: None }
        );
        assert!(session_rows::all_used(tx, "s")?.is_empty());
        Ok(())
    })
    .await
}
