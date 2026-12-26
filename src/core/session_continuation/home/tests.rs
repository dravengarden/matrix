use super::*;
use crate::actor_ledger::{HomeWriter, RecoveryEvidence, Startup};
use crate::session_rows::SessionTables;
use crate::store::session_context_home::{Tables, fixture};
use serde_json::json;

fn writer(dir: &std::path::Path) -> HomeWriter {
    let mut writer = HomeWriter::open(
        dir,
        10,
        1024,
        Startup::Live,
        RecoveryEvidence {
            deleted: &[],
            revoked: &[],
        },
    )
    .unwrap();
    writer.install_core::<SessionTables>().unwrap();
    writer.install_core::<Tables>().unwrap();
    writer
}

#[test]
fn renewal_joins_the_binding_commit_and_cannot_repeat_a_prompt() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut w = writer(dir.path());
    let here = fixture(&mut w, dir.path(), "s")?;
    let at = At {
        here: &here,
        owner: 1,
    };
    w.core::<SessionTables, _>(|tx| {
        session_rows::take(tx, "s")?;
        Ok(())
    })?;
    let before = w.core::<SessionTables, _>(|tx| at.read(tx))?;
    let mut renewal = Renewal {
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
    let refused = w.core::<SessionTables, _>(|tx| {
        at.renew(tx, &before, &renewal, |_, _, _| {
            anyhow::bail!("binding changed")
        })
    });
    assert!(refused.is_err());
    let mut marker = None;
    w.core::<SessionTables, _>(|tx| {
        assert_eq!(at.read(tx)?, before);
        at.renew(tx, &before, &renewal, |_, expected, row| {
            assert_eq!(expected.revision, 7);
            marker = Some(row);
            Ok(())
        })
    })?;
    drop(w);
    let mut w = writer(dir.path());
    w.core::<SessionTables, _>(|tx| {
        let mut log = vec![marker.unwrap()];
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
}

#[test]
fn an_uncertain_context_delivery_has_no_dispatch_exception_after_restart() -> Result<()> {
    use crate::matrix_session_rules::session::Context as Gate;
    use crate::session_context::{Delivery, Injection};
    let dir = tempfile::tempdir()?;
    let mut w = writer(dir.path());
    let here = fixture(&mut w, dir.path(), "s")?;
    let at = At {
        here: &here,
        owner: 1,
    };
    w.core::<SessionTables, _>(|tx| {
        session_rows::take(tx, "s")?;
        Ok(())
    })?;
    w.core::<SessionTables, _>(|tx| {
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
    })?;
    drop(w);
    let mut w = writer(dir.path());
    w.core::<SessionTables, _>(|tx| {
        assert_eq!(
            at.dispatch_context(tx, false, false)?,
            Gate::Held { except: None }
        );
        assert!(session_rows::all_used(tx, "s")?.is_empty());
        Ok(())
    })
}
