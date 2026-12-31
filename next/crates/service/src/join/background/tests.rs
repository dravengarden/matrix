use super::{jobs::*, *};
use ledger::Journal;
use machine_wire::{StartSession, background_command::*};
use serde_json::json;

fn worker() -> StartSession {
    StartSession{session_id:"s".into(),provider:"antigravity".into(),
    execution_binding:Some(Box::new(serde_json::from_value(json!({
      "id":"binding","schema":1,"revision":1,"access":"project",
      "runtime":{"machine_id":"runtime","cwd":"/runtime"},
      "environment":{"machine_id":"target","id":"env","incarnation":"inc","executor_digest":format!("sha256:{}","a".repeat(64)),"protocol":1},
      "workspace":{"id":"project","worktree_id":"s","cwd":"/work","source_path":"/project"}
    })).unwrap())),..Default::default()}
}
fn caller(launch: &StartSession) -> Caller<'_> {
    Caller {
        launch,
        owner: "person",
        confirmed_mode: Some("default"),
        clear_generation: 0,
    }
}
fn prepare(root: &std::path::Path) -> Result<Journal> {
    let j = Journal::create(&root.join("ledger"), &root.join("witness"))?;
    super::super::Joined::install_events(&j)?;
    j.write_with(|tx| Ok(tx.execute_batch("INSERT INTO service_sessions VALUES('s',x'7b7d')")?))?;
    Ok(j)
}
fn start(tx: &Transaction<'_>, op: &str) -> Result<String> {
    let Admission::Send {
        machine,
        request:
            Command::Start {
                command_id,
                workspace_root,
                deadline_ms,
                ..
            },
    } = reserve(tx, &caller(&worker()), op, json!({"command":"echo hi"}), 50)?
    else {
        panic!()
    };
    assert_eq!(machine, "target");
    assert_eq!(workspace_root, "/work");
    assert_eq!(deadline_ms, 600050);
    Ok(command_id)
}

#[test]
fn reconnect_never_starts_again_and_completion_is_unique() -> Result<()> {
    let root = tempfile::tempdir()?;
    let j = prepare(root.path())?;
    let id = j.write_with(|tx| start(tx, "first"))?;
    drop(j);
    let j = Journal::open(&root.path().join("ledger"), &root.path().join("witness"))?;
    j.write_with(|tx|{
        let w=worker();
        let c=caller(&w);
        assert!(matches!(reserve(tx,&c,"first",json!({"command":"echo hi"}),51)?, Admission::Replay(_)));
        assert!(matches!(reserve(tx,&c,"first",json!({"command":"echo bye"}),51)?, Admission::Refused("operation_conflict",_)));
        assert!(recover(tx,"target",30049)?.is_none());
        assert!(matches!(recover(tx,"target",30051)?,Some(Command::Reconcile{expected_ids,..}) if expected_ids==[id.as_str()]));
        assert!(read(tx,"other",&id,0,None,None,false).is_err());
        assert!(stop(tx,"other",&id,None,1).is_err());
        let report=|text:&str| ReconcileEntry::Terminal(Box::new(TerminalReport{
            command_id:id.clone(),session_id:"s".into(),status:TerminalStatus::Completed,exit_code:Some(0),
            reason:None,cleanup_confirmed:true,output_tail:text.into(),output_total_bytes:2,
            output_truncated:false,finished_at_ms:99}));
        assert!(reconcile(tx,"runtime","s",&id,report("wrong"),101).is_err());
        reconcile(tx,"target","s",&id,report("hi"),102)?;
        reconcile(tx,"target","s",&id,report("wrong"),103)?;
        assert_eq!(receipt(tx,"s","first")?["command"]["status"],"completed");
        assert_eq!(list(tx,"s",Some("completed"),None)?["commands"].as_array().unwrap().len(),1);
        assert!(matches!(read(tx,"s",&id,0,None,Some(9),true)?.1,Command::Read{wait_ms:0,max_bytes:8192,..}));
        let text:String=tx.query_row("SELECT notice_text FROM agent_background WHERE notice='owed'",[],|r|r.get(0))?;
        assert!(text.contains("output_tail:\nhi\n"));
        let request=read(tx,"s",&id,0,None,None,false)?.1;
        let preview=output(tx,"target","s",&request,None,true,120)?;
        assert_eq!(preview["output"],"hi");
        assert_eq!(preview["output_evicted"],true);
        assert!(busy(tx,"s")?);
        output(tx,"target","s",&request,None,false,121)?;
        before_trash(tx,"s")
    })
}

#[test]
fn only_bound_confirmed_workers_and_four_concurrent_starts() -> Result<()> {
    let root = tempfile::tempdir()?;
    let j = prepare(root.path())?;
    j.write_with(|tx| {
        let w = worker();
        let mut c = caller(&w);
        c.confirmed_mode = None;
        assert!(reserve(tx, &c, "a", json!({"command":"echo"}), 1).is_err());
        let mut native = worker();
        native.execution_binding = None;
        assert!(reserve(tx, &caller(&native), "a", json!({"command":"echo"}), 1).is_err());
        let id = start(tx, "a")?;
        for op in ["b", "c", "d"] {
            start(tx, op)?;
        }
        assert!(matches!(
            reserve(tx, &caller(&w), "e", json!({"command":"echo"}), 1)?,
            Admission::Refused("session_capacity", _)
        ));
        assert!(matches!(stop(tx,"s",&id,None,52)?,Some((m,Command::Stop{..})) if m=="target"));
        assert!(before_trash(tx, "s").is_err());
        Ok(())
    })
}

#[test]
fn a_late_refusal_owes_one_notice_and_a_confirmed_stop_owes_none() -> Result<()> {
    let root = tempfile::tempdir()?;
    let j = prepare(root.path())?;
    j.write_with(|tx| {
        let id = start(tx, "a")?;
        refused(tx, "target", "s", &id, ("capacity", "full"), true, 100)?;
        assert!(busy(tx, "s")?);
        assert!(stop(tx, "s", &id, None, 102)?.is_none());
        before_trash(tx, "s")?;
        let id = start(tx, "b")?;
        stop(tx, "s", &id, None, 104)?;
        scope_stopped(tx, "target", "s", &id, "clear".into(), 105)?;
        before_trash(tx, "s")?;
        assert_eq!(receipt(tx, "s", "b")?["command"]["status"], "stopped");
        Ok(())
    })
}

#[tokio::test(start_paused = true)]
async fn lost_start_reply_and_late_refusal_do_not_repeat_a_command() -> Result<()> {
    use tokio::time::{Duration, sleep};
    let root = tempfile::tempdir()?;
    let j = prepare(root.path())?;
    let w = worker();
    let c = caller(&w);
    let args = json!({"command":"echo hi"});
    let reply = launch(
        j.clone(),
        &c,
        "op",
        args.clone(),
        || 50,
        |machine, command| async move {
            assert_eq!(machine, "target");
            assert!(matches!(command, Command::Start { .. }));
            sleep(Duration::from_secs(6)).await;
            Some(Response::Refused {
                code: "capacity".into(),
                message: "full".into(),
            })
        },
    )
    .await?;
    assert_eq!(reply["error"]["code"], "outcome_unknown");
    let replay = launch(
        j.clone(),
        &c,
        "op",
        args,
        || 60,
        |_, _| async { panic!("second start") },
    )
    .await?;
    assert_eq!(replay["value"]["replayed"], true);
    assert_eq!(replay["value"]["command_id"], reply["command_id"]);
    sleep(Duration::from_secs(2)).await;
    j.read_with(|tx| {
        assert_eq!(receipt(tx, "s", "op")?["command"]["status"], "failed");
        assert_eq!(
            tx.query_row(
                "SELECT count(*) FROM agent_background WHERE notice='owed'",
                [],
                |r| r.get::<_, i64>(0)
            )?,
            1
        );
        Ok(())
    })
}

#[test]
fn hourly_limit_includes_finished_commands_and_survives_the_boundary() -> Result<()> {
    let root = tempfile::tempdir()?;
    let j = prepare(root.path())?;
    j.write_with(|tx| {
        let w = worker();
        for n in 0..60 {
            let id = start(tx, &n.to_string())?;
            scope_stopped(tx, "target", "s", &id, "clear".into(), 51)?;
        }
        let args = json!({"command":"echo hi"});
        let at = 50 + 3_600_000;
        assert!(matches!(
            reserve(tx, &caller(&w), "new", args.clone(), at)?,
            Admission::Refused("rate_limited", _)
        ));
        assert!(matches!(
            reserve(tx, &caller(&w), "new", args, at + 1)?,
            Admission::Send { .. }
        ));
        Ok(())
    })
}

#[test]
fn one_owner_shares_eight_places_across_sessions() -> Result<()> {
    let root = tempfile::tempdir()?;
    let j = prepare(root.path())?;
    j.write_with(|tx| {
        let mut w = worker();
        for session in ["x", "y"] {
            tx.execute("INSERT INTO service_sessions VALUES(?,x'7b7d')", [session])?;
            w.session_id = session.into();
            for n in 0..4 {
                assert!(matches!(
                    reserve(
                        tx,
                        &caller(&w),
                        &n.to_string(),
                        json!({"command":"echo hi"}),
                        1
                    )?,
                    Admission::Send { .. }
                ));
            }
        }
        assert!(matches!(
            reserve(tx, &caller(&worker()), "new", json!({"command":"echo"}), 2)?,
            Admission::Refused("owner_capacity", _)
        ));
        Ok(())
    })
}
