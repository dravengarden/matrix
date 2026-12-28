//! Offline predecessor check. Only the disposable directory supplied by the
//! release gate is opened. Never start a listener, Pack, provider or Machine.
#[allow(dead_code)]
mod generated;
use super::{Joined, Principal, Registration};
use actor_contract as a;
use anyhow::{Context, Result, bail, ensure};
use ledger::Journal;
use rusqlite::{Connection, Row};
use std::{fs,path::Path};

/// The gate supplies a stopped copy and the corresponding witness pair.
/// Journal::open can reconcile the copy and recover reserved attempts.
pub fn check(root: &Path) -> Result<()> {
    let _: crate::host::Config = serde_json::from_slice(&fs::read(root.join("config"))?)
        .context("predecessor cannot decode settings")?;
    let ledger = root.join("ledger");
    let path=ledger.join("ledger.sqlite");
    ensure!(path.is_file() && !path.is_symlink() && !ledger.is_symlink(),"missing stopped copy");
    let db = Connection::open_with_flags(&path,rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE|rusqlite::OpenFlags::SQLITE_OPEN_NOFOLLOW)?;
    db.execute_batch("PRAGMA trusted_schema=OFF; BEGIN")?;
    ensure!(db.query_row("PRAGMA user_version",[],|r|r.get::<_,i64>(0))?==3,"unknown ledger format");
    schema(&db)?;
    contents(&db)?;
    drop(db);
    let journal=Journal::open(&ledger,&root.join("generation"))?;
    ensure!(!journal.needs_review(),"ledger witness needs review");
    Joined::install_events(&journal)?;
    println!("project-ledger-v2 readable");
    Ok(())
}

fn schema(db:&Connection)->Result<()> {
    // Derive the native table shapes from the predecessor's own installers.
    let tmp=tempfile::tempdir()?;
    let dir=tmp.path().join("empty");
    let fresh=Journal::create(&dir,&tmp.path().join("generation"))?;
    Joined::install_events(&fresh)?;
    drop(fresh);
    let expected=Connection::open(dir.join("ledger.sqlite"))?;
    expected.execute_batch(include_str!("../../host/login/schema.sql"))?;
    let mut stmt=db.prepare("SELECT name,type FROM sqlite_schema WHERE type NOT IN ('index')")?;
    let mut rows=stmt.query([])?;
    while let Some(row)=rows.next()? {
        let name=row.get::<_,String>(0)?;
        ensure!(row.get::<_,String>(1)?=="table","unknown ledger object {name}");
        let columns=|db:&Connection|->Result<String>{
            Ok(db.query_row("SELECT coalesce(group_concat(name,','),'') FROM pragma_table_xinfo(?1)",[&name],|r| r.get(0))?)
        };
        let known=match name.as_str(){
            "service_routes"=>"scope,provider,account,machine".to_owned(),
            "service_identity"=>"id,service,original".to_owned(),
            "service_workspace_upgrade"=>"done".to_owned(),
            "backup_history"=>"singleton,completed_ms".to_owned(),
            _=>columns(&expected)?,
        };
        ensure!(!known.is_empty() && known==columns(db)?,"unknown table or column in {name}");
    }
    Ok(())
}

fn scan(db:&Connection, query:&str, check:impl Fn(&Row<'_>)->Result<()>)->Result<()>{
    let mut stmt=db.prepare(query)?;
    let mut rows=stmt.query([])?;
    while let Some(row)=rows.next()?{
        check(row).with_context(||format!("{} in {}",row.get::<_,String>(0).unwrap_or_default(),query.split(" FROM ").nth(1).unwrap_or("ledger")))?;
    }
    Ok(())
}

fn effect(e:&a::Effect)->Result<()> {
    let raw=&e.payload;
    match e.kind.as_str(){
        "start_worker"=>{serde_json::from_str::<generated::StartPayload>(raw)?;}
        "write_prompt"=>{serde_json::from_str::<generated::WritePayload>(raw)?;}
        "stop"=>{serde_json::from_str::<generated::StopPayload>(raw)?;}
        "answer_permission"=>{serde_json::from_str::<a::AnswerIntent>(raw)?;}
        _=>bail!("unknown effect kind {}",e.kind)
    }
    Ok(())
}

fn input(actor:&str,payload:&[u8])->Result<()>{
    ensure!(actor.starts_with("session:"),"unknown actor");
    match serde_json::from_slice::<a::Input>(payload)?{
        a::Input::Message(m)=>{serde_json::from_str::<generated::Command>(&m.payload)?;}
        a::Input::WorkerEvent(m)=>{serde_json::from_str::<generated::Worker>(&m.payload)?;}
        a::Input::EffectResult(_)=>{}
        a::Input::Timer(t)=>ensure!(matches!(t.payload.as_str(),"start_worker"|"write_prompt"|"stop"|"answer_permission"),"unknown timer"),
    }
    Ok(())
}

fn review(raw:&[u8])->Result<()>{
    if let Ok((kind,_,request))=serde_json::from_slice::<(String,Principal,crate::generated::Request)>(raw){
        let value=serde_json::to_value(request)?;
        ensure!(matches!(kind.as_str(),"mute"|"rename"|"hibernate"|"trash"|"restore"|"clear_conversation"|"pause"|"set_option"|"save_draft"|"drop_draft") && value["tag"]==kind,"unknown review action");
    }else{
        let (kind,_)=serde_json::from_slice::<(String,Principal)>(raw)?;
        ensure!(matches!(kind.as_str(),"steer"|"end_worker"|"end_anyway"),"unknown review kind");
    }
    Ok(())
}

fn contents(db:&Connection)->Result<()>{
    scan(db,"SELECT actor,body FROM log",|r|{
        let turn:a::Turn=serde_json::from_slice(r.get_ref(1)?.as_blob()?)?;
        let state:generated::State=serde_json::from_str(&turn.proposal.state)?;
        ensure!(turn.actor==r.get::<_,String>(0)? && turn.actor.strip_prefix("session:")==Some(&state.session) && turn.proposal.messages.is_empty(),"unknown actor or output");
        turn.proposal.effects.iter().try_for_each(effect)
    })?;
    scan(db,"SELECT recipient,payload,answer FROM deliveries",|r|{
        input(r.get_ref(0)?.as_str()?,r.get_ref(1)?.as_blob()?)?;
        if let Some(body)=r.get_ref(2)?.as_blob_or_null()?{serde_json::from_slice::<a::CommandAnswer>(body)?;}
        Ok(())
    })?;
    scan(db,"SELECT actor,payload FROM effects JOIN log USING(receipt)",|r|effect(&serde_json::from_slice(r.get_ref(1)?.as_blob()?)?))?;
    scan(db,"SELECT destination,outcome FROM attempts WHERE outcome IS NOT NULL",|r|{
        serde_json::from_slice::<a::Outcome>(r.get_ref(1)?.as_blob()?)?; Ok(())
    })?;
    scan(db,"SELECT scope,state FROM snapshots",|r|{
        account_authority::State::read(r.get_ref(1)?.as_blob()?).map_err(anyhow::Error::msg)?; Ok(())
    })?;
    scan(db,"SELECT session,epoch,frame FROM transcript_events",|r|{
        let event=transcript::Stream::new(r.get_ref(0)?.as_str()?,r.get_ref(1)?.as_str()?)?.decode(r.get(2)?)?;
        ensure!(!event.is_opaque(),"unknown transcript event");Ok(())
    })?;
    scan(db,"SELECT session,principal FROM service_reviews",|r|review(r.get_ref(1)?.as_blob()?))?;
    for query in ["SELECT session,name,initial,desired FROM service_options","SELECT session,name,initial,desired FROM service_modes","SELECT session,name,NULL,value FROM service_changes"]{
        scan(db,query,|r|{
            ensure!(matches!(r.get_ref(1)?.as_str()?,"mode"|"model"|"reasoning_effort"|"thought_level"),"unknown option");
            for index in [2,3] {
                if let Some(s)=r.get_ref(index)?.as_str_or_null()?{
                    ensure!(super::options::valid(&serde_json::from_str(s)?),"unknown setting");
                }
            }
            Ok(())
        })?;
    }
    macro_rules! decode {
        ($query:literal,$ty:ty)=>{scan(db,$query,|r|{
            serde_json::from_slice::<$ty>(r.get_ref(1)?.as_bytes()?)?; Ok(())
        })?};
    }
    decode!("SELECT session,registration FROM service_sessions", Registration);
    decode!("SELECT session,principal FROM service_ops", Principal);
    decode!("SELECT session,body FROM link_views",machine_link::View);
    decode!("SELECT destination,action FROM link_targets JOIN attempts ON id=attempt_id",machine_link::Action);
    decode!("SELECT session,body FROM service_drafts WHERE body IS NOT NULL",super::uploads::More);
    decode!("SELECT session,body FROM service_prompt_more",super::uploads::More);
    decode!("SELECT scope,reading FROM settings_turn",crate::account_contract::TurnReading);
    scan(db,"SELECT session,kind FROM service_frames WHERE kind IS NOT NULL",|r|{
        ensure!(matches!(r.get_ref(1)?.as_str()?,"context_usage"|"config_options"|"error"|"available_commands"),"unknown frame index");Ok(())
    })?;
    Ok(())
}
