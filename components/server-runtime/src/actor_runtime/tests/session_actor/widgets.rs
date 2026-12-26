use super::*;
use crate::{
    actor_ledger::WriteClass,
    server::session_actor::widgets::{Action, Write},
    store::session_widgets::{
        home::{self, WidgetTables},
        interactions::StoredInteraction,
    },
};

fn widget(action: Action) -> Command {
    Command::Widget(Box::new(Write {
        movement: "first".into(),
        admitted: 0,
        action,
    }))
}

#[tokio::test]
async fn widget_delivery_settles_only_with_the_prompt() -> Result<()> {
    let dir = tempdir()?;
    let host = begun(dir.path()).await?;
    let publish = widget(Action::Publish {
        id: "w".into(),
        document: serde_json::json!({"title":"first"}),
    });
    host.ledger().install_core::<WidgetTables>()?;
    assert!(give(&host, "unmoved", &publish).await.is_err());
    host.ledger()
        .core::<WidgetTables, _>(WriteClass::Control, |tx| {
            tx.execute(
                "INSERT INTO core_widgets_moved(singleton,generation,at_ms) VALUES(1,'first',1)",
                [],
            )?;
            Ok(())
        })
        .await?;
    give(&host, "publish", &publish).await?;
    let click = widget(Action::Click {
        id: "w".into(),
        record: StoredInteraction {
            cmid: "click".into(),
            revision: 1,
            node_id: "n".into(),
            group_key: "n".into(),
            signature: "seen".into(),
            labels: vec!["yes".into()],
            message: "yes".into(),
            created_at_ms: 2,
        },
    });
    give(&host, "click", &click).await?;
    let deliver = |message: &str| {
        widget(Action::Deliver {
            cmid: "click".into(),
            message: message.into(),
            item: "choice".into(),
            open: true,
            unread: false,
            context: Context::Open,
        })
    };
    assert!(give(&host, "wrong", &deliver("no")).await.is_err());
    assert!(state(&host).sent.is_none());
    assert_eq!(host.ledger().read(|db| home::undelivered(db, 0))?.len(), 1);
    assert!(sent(give(&host, "deliver", &deliver("yes")).await?).is_some());
    assert!(
        host.ledger()
            .read(|db| home::undelivered(db, 0))?
            .is_empty()
    );
    assert!(give(&host, "retry", &deliver("yes")).await.is_err());
    assert_eq!(host.scalar("SELECT count(*) FROM effects"), 1);
    let clear = Command::Widget(Box::new(Write {
        movement: "first".into(),
        admitted: 1,
        action: Action::Clear,
    }));
    give(&host, "clear", &clear).await?;
    assert!(give(&host, "late", &click).await.is_err());
    assert!(
        host.ledger()
            .read(|db| home::widget(db, host.cas(), S, "w"))?
            .is_none()
    );
    check(&host);
    host.shutdown().await?;
    Ok(())
}
