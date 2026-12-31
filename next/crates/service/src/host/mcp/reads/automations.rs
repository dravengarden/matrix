use super::*;
use rusqlite::OptionalExtension;
family!(
    "automations",
    [
        "automations.list",
        "automations.get",
        "automations.runs",
        "automations.run_detail",
        "automations.triage"
    ],
    |d: &Door| d.sources.resources && d.root.automations_enabled(),
    r#"export interface Cowboy{automations:{
      list(q?:{include_archived?:boolean}):Promise<{automations:unknown[]}>;
      get(id:string):Promise<{automation:unknown,recent_runs:unknown[]}>;
      runs(id:string,q?:{limit?:number}):Promise<{runs:unknown[]}>;
      run_detail(run_id:string):Promise<{run:unknown}>;
      triage(q?:{limit?:number}):Promise<{items:unknown[],unread_count:number}>;
    }}
"#
);
fn read(r: &Reader, op: &str, args: &Value) -> Read {
    let id = args["id"].as_str().or(args["automation"].as_str());
    let result = match op {
        "automations.list" => {
            only_keys(args, &["include_archived"])?;
            list(r.tx, r.owner, optional_bool(args, "include_archived")?)
        }
        "automations.get" | "automations.runs" => {
            only_keys(args, &["id", "automation", "limit"])?;
            let id = id.ok_or("invalid_argument")?;
            detail(
                r.tx,
                r.owner,
                id,
                op == "automations.get",
                page_limit(args, 20, 50)?,
            )
        }
        "automations.triage" => {
            only_keys(args, &["limit"])?;
            runs(r.tx, r.owner, None, None, page_limit(args, 25, 50)?)
                .map(|items| json!({"unread_count":items.len(),"items":items}))
        }
        _ => {
            only_keys(args, &["run_id", "id"])?;
            let run = args["run_id"].as_str().or(id).ok_or("invalid_argument")?;
            runs(r.tx, r.owner, None, Some(run), 1)
                .map(|mut items| items.pop().map_or(Value::Null, |v| json!({"run":v})))
        }
    }
    .map_err(|_| "unavailable")?;
    if result.is_null() {
        Err("not_found".into())
    } else {
        Ok(result)
    }
}
fn list(tx: &Transaction<'_>, owner: &str, archived: bool) -> anyhow::Result<Value> {
    let proposals = tx.table_exists(None, "automation_proposals")?;
    let mut stmt=tx.prepare("SELECT id,title,state,revision,due FROM automations WHERE owner=? AND (? OR state!='archived') ORDER BY id LIMIT 64")?;
    let items=stmt.query_map((owner,archived),|r|{
        let id:String=r.get(0)?;
        let state:String=r.get(2)?;
        let proposal:Option<u64>=if proposals {
            tx.query_row("SELECT revision FROM automation_proposals WHERE owner=? AND id=?",(owner,&id),|row|row.get(0)).optional()?
        }else{None};
        let revision:u64=r.get(3)?;
        Ok(json!({"id":id,"slug":id,"title":r.get::<_,String>(1)?,"state":state,"revision":revision,
        "pending_revision_id":proposal.or((state=="pending").then_some(revision)).map(|v|v.to_string()),
        "active_revision_id":matches!(state.as_str(),"active"|"paused").then(||revision.to_string()),
        "next_due_at_ms":r.get::<_,Option<u64>>(4)?}))
    })?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(json!({"enabled":true,"colocated_trusted_unattended_enabled":false,"automations":items}))
}
fn detail(
    tx: &Transaction<'_>,
    owner: &str,
    id: &str,
    get: bool,
    limit: usize,
) -> anyhow::Result<Value> {
    let rows = list(tx, owner, true)?;
    let Some(row) = rows["automations"]
        .as_array()
        .and_then(|a| a.iter().find(|r| r["id"] == id))
    else {
        return Ok(Value::Null);
    };
    let items = runs(tx, owner, Some(id), None, limit)?;
    if !get {
        return Ok(json!({"automation_id":id,"runs":items}));
    }
    let summary = json!({"id":row["revision"].to_string(),"title":row["title"]});
    let pending = if row["state"] != "pending" && row["pending_revision_id"].is_string() {
        let title:String=tx.query_row("SELECT json_extract(CAST(plan AS TEXT),'$.title') FROM automation_proposals JOIN automation_revisions USING(owner,id,revision) WHERE owner=? AND id=?",(owner,id),|r|r.get(0))?;
        json!({"id":row["pending_revision_id"],"title":title})
    } else {
        summary.clone()
    };
    Ok(
        json!({"automation":row,"recent_runs":items,"file_window":null,
        "active_revision_summary":row["active_revision_id"].as_str().map(|_|&summary),
        "pending_revision_summary":row["pending_revision_id"].as_str().map(|_|&pending)}),
    )
}
fn runs(
    tx: &Transaction<'_>,
    owner: &str,
    id: Option<&str>,
    run: Option<&str>,
    limit: usize,
) -> anyhow::Result<Vec<Value>> {
    let mut stmt=tx.prepare("SELECT session,id,revision,state,title,created,seen FROM automation_runs
        WHERE owner=?1 AND (?2 IS NULL OR id=?2) AND (?3 IS NULL OR session=?3)
        AND (?2 IS NOT NULL OR ?3 IS NOT NULL OR (seen IS NULL AND state NOT IN ('queued','starting','running')))
        ORDER BY rowid DESC LIMIT ?4")?;
    Ok(stmt.query_map((owner,id,run,limit),|r|{
        let session:String=r.get(0)?;
        let state:String=r.get(3)?;
        Ok(json!({"id":session,"session_id":session,"automation_id":r.get::<_,String>(1)?,"revision_id":r.get::<_,u64>(2)?.to_string(),
        "state":if state=="launch_unknown"{"unknown"}else{&state},"headline":r.get::<_,String>(4)?,"created_at_ms":r.get::<_,u64>(5)?,"seen_at_ms":r.get::<_,Option<u64>>(6)?}))
    })?.collect::<rusqlite::Result<_>>()?)
}
