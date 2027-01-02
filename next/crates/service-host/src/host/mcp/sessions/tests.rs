//! Differential fixture. The request corpus is also run by the legacy
//! session_reads tests against their Hub, with its generated draft id.
use super::*;
use crate::{host::mcp::Policy, join::Joined};
use anyhow::Result;
use ledger::Journal;

/// The door of the worker of n-parent; `holder` has the draft and the frame.
pub fn fixture_of(holder: &str) -> Result<((tempfile::TempDir, Journal), Door)> {
    let dir = tempfile::tempdir()?;
    let db = Journal::create(&dir.path().join("db"), &dir.path().join("stamp"))?;
    Joined::install_events(&db)?;
    let worker: Session = serde_json::from_value(json!({
        "account":"test","epoch":1,"worker":"worker","launch":{
            "session_id":"n-parent","provider":"codex","provider_account_id":"default",
            "provider_version":"1","provider_generation_digest":"test","cwd":"/fixture",
            "system":false,"generation":"test","adopt_only":false
        }
    }))?;
    let view = View::new(worker.clone()).map_err(|_| anyhow::anyhow!("fixture"))?;
    db.write_with(|tx|{
        for (id,owner) in [("n-parent","me"),("mine","me"),("foreign","other")]{
            tx.execute("INSERT INTO service_sessions VALUES(?,?)",(id,serde_json::to_vec(&json!({"owner":{"Person":owner},"provider":"codex","creation":"start","digest":"test"}))?))?;
        }
        tx.execute("INSERT INTO link_views VALUES('n-parent',?)",[serde_json::to_vec(&view)?])?;
        tx.execute("INSERT INTO service_drafts VALUES(?,'q2',1,?)",(holder,serde_json::to_vec(&json!({"text":"other session draft","content":null}))?))?;
        tx.execute("INSERT INTO service_projects(session,machine,root,cwd) VALUES(?,'fixture','/fixture','/fixture')",[holder])?;
        tx.execute("INSERT INTO transcript_heads VALUES(?,'w',1,1,1,0)",[holder])?;
        frame_of(tx,holder,1,json!({"event":"update","cmid":"private","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"other session reply"}}}))?;
        Ok(())
    })?;
    Ok((
        (dir, db.clone()),
        Door {
            wait_ms: None,
            root: Joined::new(db, Default::default(), "test".into()),
            policy: Policy {
                mode: Mode::Tasks,
                limits: Default::default(),
            },
            binding: worker,
            peers: Default::default(),
            sources: Default::default(),
            machine: "fixture".into(),
            programs: false,
            docs: false,
            selection: false,
        },
    ))
}

pub fn frame_of(tx: &Transaction<'_>, id: &str, seq: u64, event: Value) -> Result<()> {
    let raw = json!({"frame":{"type":"worker_event","session_id":id,"event":event}});
    tx.execute(
        "INSERT INTO transcript_events VALUES(?,'w',?,?)",
        (id, seq, raw.to_string()),
    )?;
    tx.execute(
        "INSERT INTO service_frames VALUES(?1,?2,'w',?2,0,NULL)",
        (id, seq),
    )?;
    Ok(())
}

#[cfg(feature = "mcp-fixture")]
pub fn with_automations(root: Joined) -> Joined {
    root.with_offers(crate::join::manage::Offers {
        automations: true,
        ..Default::default()
    })
}

#[cfg(feature = "mcp-fixture")]
pub fn seed(
    tx: &Transaction<'_>,
    owner: &str,
    accounts: &crate::join::profiles::Accounts,
) -> Result<()> {
    crate::join::profiles::seed(tx, owner, accounts)
}
