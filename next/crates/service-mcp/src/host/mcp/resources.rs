#[cfg(test)]
use super::{Ask, reads};
#[cfg(test)]
use serde_json::{Value, json};
pub(super) use service_core::host::mcp::resources::*;
#[cfg(test)]
#[tasks::test]
async fn automation_mutations_enforce_placement_replay_and_no_approval() -> anyhow::Result<()> {
    use super::{dispatch, sessions::tests::fixture_of};
    let (_dir, mut d) = fixture_of("mine")?;
    let s = std::sync::Arc::get_mut(&mut d.sources).unwrap();
    s.owner = "me".into();
    s.resources = true;
    d.root = service_core::host::mcp::sessions::tests::with_automations(d.root);
    _dir.1.write_with(|tx|{
        for (id,owner,machine) in [("a","me","fixture"),("b","other","fixture"),("c","me","remote")]{
            let plan=json!({"title":"test","machine":machine,"account":"one","text":"private","project":"demo","every_ms":0,"window_ms":0});
            tx.execute("INSERT INTO automations(owner,id,title,revision,state,account,plan,every_ms,window_ms,binding) VALUES(?,?,'test',2,'active','one',?,0,0,'')",(owner,id,serde_json::to_vec(&plan)?))?;
        }
        Ok(())
    })?;
    let invoke = |action: &str, arguments: Value, op: Option<&str>| {
        dispatch(
            d.clone(),
            Ask {
                action: action.into(),
                arguments,
                operation: op.map(str::to_owned),
            },
        )
    };
    let list = invoke("automations.list", json!({}), None).await;
    assert_eq!(list["value"]["automations"].as_array().unwrap().len(), 2);
    assert!(!list.to_string().contains("private"));
    for id in ["b", "c"] {
        assert_eq!(
            invoke("automations.pause", json!({"automation":id}), Some("pause")).await["state"],
            "error"
        );
    }
    for replayed in [false, true] {
        let result = invoke(
            "automations.pause",
            json!({"automation":"a"}),
            Some("pause"),
        )
        .await;
        assert_eq!(result["value"]["replayed"], replayed, "{result}");
        assert_eq!(result["value"]["automation"]["revision"], 3);
    }
    assert_eq!(
        invoke(
            "receipts.get",
            json!({"domain":"automations","operation":"pause"}),
            None
        )
        .await["value"]["status"],
        "committed"
    );
    for action in [
        "automations.approve",
        "automations.resume",
        "automations.report_outcome",
    ] {
        assert_eq!(
            invoke(action, json!({"automation":"a"}), Some("bad")).await["state"],
            "error"
        );
    }
    // A run by hand: the plan is active, on this Machine and of this owner.
    let run =
        |id: &str, op: &str| invoke("automations.run_now", json!({"automation":id}), Some(op));
    assert_eq!(run("a", "r").await["error"]["code"], "not_runnable");
    for id in ["b", "c", "none"] {
        assert_eq!(run(id, "r").await["state"], "error");
    }
    _dir.1.write_with(|tx| {
        tx.execute("UPDATE automations SET state='active' WHERE id='a'", [])?;
        Ok(())
    })?;
    let first = run("a", "r1").await;
    assert_eq!(first["value"]["run"]["state"], "queued", "{first}");
    let again = run("a", "r1").await;
    assert_eq!(again["value"]["replayed"], true);
    assert_eq!(again["value"]["run"], first["value"]["run"]);
    assert_eq!(
        run("a", "r2").await["error"]["code"],
        "manual_run_rate_limited"
    );
    let runs: u32 = _dir.1.read_with(|tx| {
        Ok(tx.query_row("SELECT count(*) FROM automation_runs", [], |r| r.get(0))?)
    })?;
    assert_eq!(runs, 1);
    Ok(())
}

pub(super) mod layout {
    #[cfg(test)]
    use super::*;
    pub(in crate::host::mcp) use service_core::host::mcp::resources::layout::{FAMILY, TOPIC};
    #[cfg(test)]
    mod tests {
        use super::super::super::dispatch;
        use super::*;
        #[tasks::test]
        async fn layout_mcp_is_opt_in_scoped_and_replayable() -> anyhow::Result<()> {
            let (_dir, mut d) = super::super::super::sessions::tests::fixture_of("mine")?;
            let edit = |op: &str, rev: u64, changes: Value| Ask {
                action: "preferences.update".into(),
                operation: Some(op.into()),
                arguments: json!({"scope":"about","expected_revision":rev,"changes":changes}),
            };
            let first = || edit("a", 0, json!({"usage_windows":["bound-x::auto::W::5h"]}));
            let receipt = || Ask {
                action: "receipts.get".into(),
                operation: None,
                arguments: json!({"domain":"preferences","operation":"a"}),
            };
            assert_eq!(
                dispatch(d.clone(), first()).await["error"]["code"],
                "capability_disabled"
            );
            let mut s = reads::Sources::default();
            s.layout_write = true;
            d.sources = std::sync::Arc::new(s);
            assert_eq!(
                dispatch(d.clone(), first()).await["error"]["code"],
                "permission_denied"
            );
            std::sync::Arc::get_mut(&mut d.sources).unwrap().owner = "me".into();
            for changes in [
                json!({"enabled":true}),
                json!({"usage_windows":["bad"]}),
                json!({"usage_order":["a","a"]}),
            ] {
                assert_eq!(
                    dispatch(d.clone(), edit("a", 0, changes)).await["error"]["code"],
                    "invalid_preferences"
                );
            }
            let saved = dispatch(d.clone(), first()).await;
            assert_eq!(saved["value"]["preferences"]["revision"], 1, "{saved}");
            let hide = || json!({"usage_top_bar_hidden":["bound-x"]});
            assert_eq!(
                dispatch(d.clone(), edit("a", 1, hide())).await["error"]["code"],
                "operation_conflict"
            );
            assert_eq!(
                dispatch(d.clone(), edit("b", 0, hide())).await["error"]["code"],
                "revision_conflict"
            );
            assert_eq!(
                dispatch(d.clone(), edit("c", 1, hide())).await["value"]["preferences"]["revision"],
                2
            );
            assert_eq!(dispatch(d.clone(), first()).await, saved);
            assert_eq!(dispatch(d.clone(), receipt()).await, saved);
            std::sync::Arc::get_mut(&mut d.sources).unwrap().owner = "other".into();
            assert_eq!(
                dispatch(d, receipt()).await["error"]["code"],
                "permission_denied"
            );
            Ok(())
        }
    }
}
