//! Read only committed rows. In particular, a worker frame is not public
//! merely because it arrived. Only indexed, applied events enter a transcript.
use super::*;
use anyhow::Result;
use ledger::Journal;

fn binding(tx: &Transaction<'_>, id: &str) -> Result<Option<View>> {
    let raw: Option<Vec<u8>> = tx
        .query_row("SELECT body FROM link_views WHERE session=?", [id], |r| {
            r.get(0)
        })
        .optional()?;
    Ok(raw.map(|b| serde_json::from_slice(&b)).transpose()?)
}

// As in the old system, neither a mute nor an open issue hides a session.
fn registered(tx: &Transaction<'_>, id: &str) -> Result<Option<Value>> {
    let raw: Option<Vec<u8>> = tx
        .query_row(
            "SELECT registration FROM service_sessions WHERE session=?1
        AND NOT EXISTS(SELECT 1 FROM service_trash WHERE session=?1)",
            [id],
            |r| r.get(0),
        )
        .optional()?;
    Ok(raw.map(|b| serde_json::from_slice(&b)).transpose()?)
}

/// Whether this exact launch still works for its session.
fn bound(tx: &Transaction<'_>, worker: &Session) -> Result<bool> {
    let id = &worker.launch.session_id;
    let Some(v) = binding(tx, id)? else {
        return Ok(false);
    };
    if v.binding != *worker
        || worker.worker.is_none()
        || worker.launch.system
        || v.exited
        || v.held
        || v.crashed
        || v.worker_fault
        || v.unreachable
        || v.uncertain_effect
    {
        return Ok(false);
    }
    let mut ending = tx.prepare(
        "SELECT 1 FROM service_ends WHERE session=?1 AND epoch=?2
         UNION ALL SELECT 1 FROM service_cleared WHERE session=?1 AND epoch=?2 AND done=0",
    )?;
    Ok(!ending.exists((id, worker.epoch))?)
}

/// The session of the worker itself. A person's mute or a pending review
/// closes it to others, not to its own agent.
pub(super) fn own(tx: &Transaction<'_>, worker: &Session) -> Result<bool> {
    Ok(bound(tx, worker)?
        && registered(tx, &worker.launch.session_id)?
            .is_some_and(|reg| reg["provider"] == worker.launch.provider))
}

pub fn caller(tx: &Transaction<'_>, worker: &Session) -> Result<Option<String>> {
    let id = &worker.launch.session_id;
    if !bound(tx, worker)? {
        return Ok(None);
    }
    let Some(reg) = registered(tx, id)? else {
        return Ok(None);
    };
    if reg["provider"] != worker.launch.provider {
        return Ok(None);
    }
    Ok(reg["owner"]["Person"]
        .as_str()
        .filter(|s| !s.trim().is_empty() && s.len() <= 512)
        .map(str::to_owned))
}

impl Reader<'_> {
    pub fn visible(&self, id: &str) -> Result<bool> {
        Ok(
            registered(self.tx, id)?.is_some_and(|r| r["owner"] == json!({"Person":self.owner}))
                && binding(self.tx, id)?.is_none_or(|v| !v.binding.launch.system),
        )
    }
    pub(super) fn ids(&self, after: &str) -> Result<Vec<String>> {
        let mut stmt = self
            .tx
            .prepare("SELECT session FROM service_sessions WHERE session>? ORDER BY session")?;
        Ok(stmt
            .query_map([after], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }
    /// Provider, Machine and pause of each visible session, for the Cards.
    pub fn index(&self, limit: usize) -> Result<Vec<(String, String, String, bool)>> {
        let mut found = Vec::new();
        for id in self.ids("")? {
            if found.len() == limit {
                break;
            }
            if !self.visible(&id)? {
                continue;
            }
            let reg = registered(self.tx, &id)?.context("missing session")?;
            let (machine, paused) = self.tx.query_row(
                "SELECT coalesce((SELECT machine FROM service_projects WHERE session=?1),''),
                 EXISTS(SELECT 1 FROM service_paused WHERE session=?1)",
                [&id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            let provider = reg["provider"].as_str().unwrap_or_default().to_owned();
            found.push((id, provider, machine, paused));
        }
        Ok(found)
    }
    /// First and last event, by the sequence that the event reads use.
    pub fn event_bounds(&self, id: &str) -> Result<(Option<u64>, Option<u64>)> {
        Ok(self.tx.query_row(
            "SELECT min(position)-1,max(position)-1 FROM service_frames WHERE session=? AND position>?",
            (id, self.cleared(id)?),
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?)
    }
    /// Positions only. Nothing of a private event is told.
    pub fn event_positions(&self, id: &str, from: u64, to: u64, take: usize) -> Result<Vec<u64>> {
        let mut found = self.tx.prepare(
            "SELECT position-1 FROM service_frames WHERE session=?1 AND position>?2
             AND position>?3 AND position<=?3+?4 ORDER BY position",
        )?;
        let count = (to.saturating_add(1).saturating_sub(from)).min(take as u64);
        let from = from.min(i64::MAX as u64 / 2);
        Ok(found
            .query_map((id, self.cleared(id)?, from, count), |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }
    fn cleared(&self, id: &str) -> Result<u64> {
        Ok(self
            .tx
            .query_row(
                "SELECT position FROM service_cleared WHERE session=?",
                [id],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or_default())
    }
    /// Older figures are about a conversation that the agent no longer has.
    fn renewed(&self, id: &str) -> Result<u64> {
        Ok(self.tx.query_row(
            "SELECT coalesce(max(position),0) FROM service_cache_boundaries WHERE session=?",
            [id],
            |r| r.get(0),
        )?)
    }
    pub fn info(&self, id: &str, usage_only: bool) -> Result<Value> {
        let tx = self.tx;
        let reg = registered(tx, id)?.context("missing session")?;
        let provider = &reg["provider"];
        let cleared = self.cleared(id)?;
        let raw: Option<String> = tx.query_row(
            "SELECT e.frame FROM service_frames f INDEXED BY service_frame_kind
             JOIN transcript_events e USING(session,epoch,seq)
             WHERE f.session=? AND f.kind='context_usage' AND f.position>? ORDER BY f.position DESC LIMIT 1",
            (id,cleared.max(self.renewed(id)?)),|r|r.get(0)).optional()?;
        let frame = raw.and_then(|raw| serde_json::from_str::<Value>(&raw).ok());
        let usage = if let Some(mut frame) = frame {
            let event = frame.pointer_mut("/frame/event").context("usage")?;
            json!({"used":event["used"],"size":event["size"],"raw":event["raw"],
                "observed_at_ms":event["observed_at_ms"].as_i64().unwrap_or_default()})
        } else {
            Value::Null
        };
        let context = usage["size"]
            .as_u64()
            .filter(|&size| size > 0)
            .map(|size| json!({"used":usage["used"],"size":size}));
        if usage_only {
            let account = if binding(tx, id)?.is_none() {
                None
            } else {
                match provider.as_str() {
                    Some("codex") => Some("openai"),
                    Some("antigravity") => Some("antigravity"),
                    Some("claude-code") => Some("anthropic"),
                    Some("grok") => Some("xai"),
                    Some(
                        "codex-deepseek" | "claude-deepseek" | "deepseek-harness"
                        | "matrix-pi-deepseek",
                    ) => Some("deepseek"),
                    _ => None,
                }
            };
            return Ok(
                json!({"session_id":id,"provider":provider,"account":account,"context":context,"usage":usage}),
            );
        }
        let v = binding(tx, id)?;
        let launch = v.as_ref().map(|v| &v.binding.launch);
        let status = match &v {
            None => "starting",
            Some(v) if v.crashed => "crashed",
            Some(v) if v.exited => "exited",
            Some(v) if v.turn.is_some() => "busy",
            Some(v) if v.ready.is_some() => "running",
            _ => "starting",
        };
        let (title,machine,workspace,cwd,paused,drafts,events):(String,String,Option<String>,Option<String>,bool,u64,u64)=tx.query_row(
            "SELECT coalesce((SELECT title FROM service_activity WHERE session=?1),''),
            coalesce((SELECT machine FROM service_projects WHERE session=?1),''),
            (SELECT root FROM service_projects WHERE session=?1),(SELECT cwd FROM service_projects WHERE session=?1),
            EXISTS(SELECT 1 FROM service_paused WHERE session=?1),
            (SELECT count(*) FROM service_drafts WHERE session=?1 AND body IS NOT NULL),
            (SELECT count(*) FROM service_frames WHERE session=?1 AND position>?2)",(id,cleared),|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?,r.get(6)?)))?;
        let workspace = reg["scope"]
            .as_str()
            .and_then(|s| s.strip_prefix("project/")?.split_once('/'))
            .map(|(_, name)| name)
            .or(workspace.as_deref());
        let execution = launch
            .and_then(|l| l.execution_binding.as_deref())
            .map(|binding| {
                use machine_wire::execution::LaunchBinding;
                let (machine, w) = match binding {
                    LaunchBinding::Split(b) => (&b.environment.machine_id, &b.workspace),
                    LaunchBinding::Colocated(b) => (&b.pending.machine_id, &b.workspace),
                    LaunchBinding::Image(_) => return Value::Null,
                };
                json!({"machine":machine,"workspace":w.id,"cwd":w.cwd})
            });
        let cwd = launch
            .map(|l| l.cwd.as_str())
            .or(cwd.as_deref())
            .unwrap_or_default();
        Ok(json!({"id":id,"title":title,"provider":provider,
            "provider_account_id":launch.map(|l|l.provider_account_id.as_str()).unwrap_or("default"),
            "provider_version":launch.map(|l|l.provider_version.as_str()).unwrap_or_default(),
            "status":status,"machine":machine,"workspace":workspace,"cwd":cwd,
            "execution":execution,"paused":paused,"queued":self.queue(id)?.len(),"drafts":drafts,"events":events,
            "background_tasks":0,"context":context}))
    }

    fn queue(&self, id: &str) -> Result<Vec<String>> {
        let Some(turn) = Journal::read_in(self.tx, &format!("session:{id}"), None)? else {
            return Ok(vec![]);
        };
        let state: Value = serde_json::from_str(&turn.proposal.state)?;
        let mut queue: Vec<String> = state
            .pointer("/cursor/queue")
            .map(|q| serde_json::from_value(q.clone()))
            .transpose()?
            .unwrap_or_default();
        let mut stmt = self
            .tx
            .prepare("SELECT id FROM steer_reservations WHERE session=? AND body IS NULL")?;
        for hidden in stmt.query_map([id], |r| r.get::<_, String>(0))? {
            let hidden = hidden?;
            queue.retain(|key| key != &hidden);
        }
        Ok(queue)
    }

    pub(super) fn messages(
        &self,
        id: &str,
        drafts: bool,
        target: Option<&str>,
    ) -> Result<Vec<Value>> {
        if !drafts {
            return self
                .queue(id)?
                .into_iter()
                .filter(|key| target.is_none_or(|t| t == key))
                .map(|key| queued(self.tx, id, &key))
                .collect();
        }
        let mut stmt = self.tx.prepare(
            "SELECT d.id,d.body,t.schedule FROM service_drafts d
          LEFT JOIN service_draft_positions p USING(session,id)
          LEFT JOIN draft_timers t ON t.session=d.session AND t.id=d.id AND t.revision=d.revision
          WHERE d.session=?1 AND d.body IS NOT NULL AND (?2 IS NULL OR d.id=?2)
          ORDER BY p.rank IS NULL,p.rank,d.rowid",
        )?;
        let mut rows = stmt.query((id, target))?;
        let mut out = vec![];
        while let Some(r) = rows.next()? {
            let body: Value = serde_json::from_slice(r.get_ref(1)?.as_blob()?)?;
            let mut v = message(r.get_ref(0)?.as_str()?, &body);
            if let Some(schedule) = r.get::<_, Option<Vec<u8>>>(2)? {
                v["scheduled_at_ms"] =
                    serde_json::from_slice::<Value>(&schedule)?["fire_at_ms"].take();
            }
            out.push(v)
        }
        Ok(out)
    }
}

fn message(key: &str, body: &Value) -> Value {
    json!({"id":key,"text":body["text"],"attachments":body["content"].as_array().map_or(0,Vec::len)})
}

fn command(tx: &Transaction<'_>, id: &str, key: &str) -> Result<Value> {
    let raw: Vec<u8> = tx.query_row(
        "SELECT payload FROM deliveries WHERE recipient=? AND input_id=?",
        (format!("session:{id}"), key),
        |r| r.get(0),
    )?;
    let actor_contract::Input::Message(m) = actor_contract::decode(&raw)? else {
        anyhow::bail!("expected command")
    };
    Ok(serde_json::from_str(&m.payload)?)
}

fn queued(tx: &Transaction<'_>, id: &str, key: &str) -> Result<Value> {
    let op = format!("command:{key}");
    let data = command(tx, id, &op)?;
    let text = data["first"]["text"]
        .as_str()
        .or_else(|| data["prompt"]["text"].as_str())
        .context("prompt")?;
    let raw: Option<Vec<u8>> = tx
        .query_row(
            "SELECT body FROM service_prompt_more WHERE session=? AND id=?",
            (id, &op),
            |r| r.get(0),
        )
        .optional()?;
    let mut body = if let Some(bytes) = raw {
        ensure!(
            text == format!("prompt-sha256:{:x}", Sha256::digest(&bytes)),
            "prompt receipt mismatch"
        );
        serde_json::from_slice(&bytes)?
    } else {
        json!({"text":text})
    };
    if let Some(edit) = tx
        .query_row(
            "SELECT decision FROM service_replacements WHERE session=? AND id=?",
            (id, &op),
            |r| r.get::<_, String>(0),
        )
        .optional()?
    {
        let edit = command(tx, id, &edit)?;
        ensure!(
            edit["tag"] == "replace"
                && edit["by"] == "person"
                && edit["prompt"] == key
                && edit["text"].is_string(),
            "wrong replacement"
        );
        body["text"] = edit["text"].clone();
    }
    Ok(message(key, &body))
}

// A service position is stable across worker restarts. Leave holes for
// private frames. Never return a raw runtime event as a fallback.
fn public(raw: &str) -> Result<Option<Event>> {
    let mut v = match serde_json::from_str::<Value>(raw) {
        Ok(mut frame) => frame
            .pointer_mut("/frame/event")
            .map(Value::take)
            .unwrap_or_default(),
        Err(_) => return Ok(None),
    };
    let kind = match v["event"].as_str() {
        Some("update") => "update",
        Some("permission_request") => "permission_request",
        Some("permission_resolved") => "permission_resolved",
        Some("turn_ended") => "turn_end",
        Some("status") => {
            let status = v["state"].take();
            if status == "draining" {
                return Ok(None);
            }
            v["status"] = status;
            "lifecycle"
        }
        _ => return Ok(None),
    };
    v["kind"] = json!(kind);
    Ok(Some(serde_json::from_value(v)?))
}

impl Reader<'_> {
    pub(super) fn window(
        &self,
        id: &str,
        after: Option<u64>,
        before: Option<u64>,
        limit: usize,
    ) -> Result<(Vec<Envelope>, bool), String> {
        available(self.frames(id, after, before, limit))
    }
    fn frames(
        &self,
        id: &str,
        after: Option<u64>,
        before: Option<u64>,
        limit: usize,
    ) -> Result<(Vec<Envelope>, bool)> {
        let order = if after.is_some() { "ASC" } else { "DESC" };
        let mut stmt = self.tx.prepare(&format!(
            "SELECT f.position,e.frame FROM service_frames f
            CROSS JOIN transcript_events e USING(session,epoch,seq)
            WHERE f.session=? AND f.position>? AND f.position<? ORDER BY f.position {order}"
        ))?;
        let bound = |n: u64| n.min(i64::MAX as u64);
        let cleared = self.cleared(id)?;
        let from = bound(after.map_or(0, |n| n.saturating_add(1))).max(cleared);
        let to = bound(before.unwrap_or(u64::MAX).saturating_add(1));
        let mut rows = stmt.query((id, from, to))?;
        let mut out = Vec::new();
        let mut start = from == cleared
            || !self
                .tx
                .prepare(
                    "SELECT 1 FROM service_frames WHERE session=? AND position<=? AND position<? AND position>?",
                )?
                .exists((id, from, to, cleared))?;
        let mut bytes = 0usize;
        while let Some(row) = rows.next()? {
            let raw = row.get_ref(1)?.as_str()?;
            let Some(event) = public(raw)? else { continue };
            if out.len() == limit {
                if after.is_none() {
                    start = false
                }
                break;
            }
            let seq = row.get::<_, u64>(0)? - 1;
            if limit != protocol::EVENT_WINDOW {
                let mut envelope = serde_json::to_value(&event)?;
                envelope["seq"] = json!(seq);
                envelope["session_id"] = json!(id);
                bytes += serde_json::to_vec(&envelope)?.len();
                if !out.is_empty() && bytes > 512 * 1024 {
                    start = false;
                    break;
                }
            }
            out.push(Envelope { seq, event });
        }
        if after.is_none() {
            out.reverse()
        }
        Ok((out, start))
    }
}
