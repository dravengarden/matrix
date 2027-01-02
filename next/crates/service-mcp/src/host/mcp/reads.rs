#[cfg(test)]
use serde_json::{Value, json};
pub(super) use service_core::host::mcp::reads::*;
#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::mcp::sessions::tests::{fixture_of, invoke};

    // The person is asked to look at an open issue. The agent reads on.
    #[tasks::test]
    async fn a_mute_or_an_open_issue_refuses_no_read_and_trash_does() -> anyhow::Result<()> {
        let (_dir, mut door) = fixture_of("n-parent")?;
        door.sources = std::sync::Arc::new(Sources::fixture("me", true, Value::Null));
        _dir.1.write_with(|tx| {
            tx.execute_batch(
                "INSERT INTO service_muted VALUES('n-parent');
                 INSERT INTO service_unbound VALUES(1,'n-parent','w',1);
                 INSERT INTO service_answer_refusals(session,worker,position)
                  VALUES('n-parent','w',1);",
            )?;
            Ok(())
        })?;
        let reads = [
            ("accounts.list", json!({})),
            ("configuration.read", json!({"scope":"mcp"})),
            ("preferences.schema", json!({})),
        ];
        for (op, args) in &reads {
            let read = invoke(&door, op, args.clone()).await;
            assert_eq!(read["state"], "ok", "{op} {read}");
        }
        _dir.1.write_with(|tx| {
            tx.execute("INSERT INTO service_trash VALUES('n-parent',1)", [])?;
            Ok(())
        })?;
        for (op, args) in &reads {
            let read = invoke(&door, op, args.clone()).await;
            assert_eq!(read["error"]["code"], "permission_denied", "{op} {read}");
        }
        Ok(())
    }
}

#[cfg(test)]
pub(super) mod configuration {
    use super::*;
    pub(in crate::host::mcp) use service_core::host::mcp::reads::configuration::{FAMILY, TOPIC};
    #[tasks::test]
    async fn schema_names_only_supported_settings_and_uses_the_live_handle() -> anyhow::Result<()> {
        use crate::host::mcp::sessions::tests::{fixture_of, invoke};
        let (_dir, mut door) = fixture_of("mine")?;
        door.sources = std::sync::Arc::new(Sources::fixture("me", false, json!({"folders":true})));
        for (scope, key) in [
            ("service", "sessions.hibernate_after"),
            ("device", "capacity.max_sessions"),
        ] {
            let answer = invoke(
                &door,
                "configuration.schema",
                json!({"scope":scope,"path":"/fields"}),
            )
            .await;
            let fields = answer["value"]["page"]["data"]
                .as_array()
                .expect("field list");
            assert!(fields.iter().any(|f| f["key"] == key));
            assert!(
                fields
                    .iter()
                    .all(|f| f["key"] != "auth.pinned_custody_allowed"
                        && f["key"] != "accounts.native_claude_login")
            );
        }
        let answer = invoke(
            &door,
            "configuration.read",
            json!({"scope":"service","path":"/fields"}),
        )
        .await;
        assert!(
            answer["value"]["page"]["data"]
                .as_array()
                .is_some_and(|fields| fields.iter().any(|f| f["key"] == "calls.max_per_hour"))
        );
        let change = matrix_config::check_text(
            matrix_config::Scope::Service,
            "schema = 1\n[sessions]\nhibernate_after = \"12m\"\n",
            None,
        );
        assert!(door.sources.reload(&change));
        let live = invoke(
            &door,
            "configuration.read",
            json!({"scope":"service","path":"/idle_hibernate_ms"}),
        )
        .await;
        assert_eq!(live["value"]["page"]["data"], 720000);
        assert_ne!(live["value"]["revision"], answer["value"]["revision"]);
        Ok(())
    }
}
