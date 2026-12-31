use super::*;
use crate::http::Backend;
use axum::{Extension, Json, Router, http::StatusCode as Code, routing::post};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    revision: i64,
    node_id: String,
    #[serde(default)]
    values: Vec<String>,
    message_sha256: Option<String>,
}
#[derive(Clone)]
pub(in crate::join) struct Click {
    session: String,
    id: String,
    revision: i64,
    node: String,
    values: Vec<String>,
    cmid: String,
}
tokio::task_local! {static CLICK:Click;}
pub(in crate::join) fn current(s: &str, op: &str) -> Option<Click> {
    CLICK
        .try_with(|c| (c.session == s && c.cmid == op).then(|| c.clone()))
        .ok()
        .flatten()
}
impl Click {
    pub(in crate::join) fn commit(&self, tx: &Transaction<'_>, s: &str, now: u64) -> Result<()> {
        let mut w = load(tx, s, &self.id)?.context("unknown_widget")?;
        ensure!(
            !w.closed && w.revision == self.revision && !clearing::waits(tx, s)?,
            "stale"
        );
        let d = interactions::decide(&w.document, &w.handle, w.revision, &self.node, &self.values)
            .map_err(|_| anyhow::anyhow!("invalid decision"))?;
        ensure!(
            interactions::decision_cmid(s, &self.id, w.revision, &d) == self.cmid
                && !w
                    .decisions
                    .iter()
                    .any(|r| r.active && r.group_key == d.group_key),
            "decided"
        );
        w.decisions.insert(
            0,
            Record {
                active: true,
                cmid: self.cmid.clone(),
                revision: w.revision,
                node_id: d.node_id,
                group_key: d.group_key,
                signature: d.signature,
                labels: d.labels,
                message: d.message,
                created_at_ms: now.try_into()?,
            },
        );
        let mut n = 0;
        w.decisions.retain(|r| {
            n += 1;
            n <= 20 || r.active
        });
        w.state_version += 1;
        w.updated_at_ms = now;
        w.save(tx, s)
    }
}
type Reply = (Code, Json<Value>);
fn refused(code: Code, reason: &str) -> Reply {
    (code, Json(json!({"code":reason})))
}
impl Joined {
    pub(crate) fn widget_routes(&self, enabled: bool) -> Router {
        if !enabled {
            return Router::new();
        }
        let root = self.clone();
        Router::new().route(
            "/v1/widgets/{session}/{id}/interactions",
            post(
                move |Extension(w): Extension<Caller>,
                      axum::extract::Path((s, id)): axum::extract::Path<(String, String)>,
                      Json(q): Json<Input>| async move {
                    root.interact(w, s, id, q)
                        .await
                        .unwrap_or_else(|_| refused(Code::SERVICE_UNAVAILABLE, "unavailable"))
                },
            ),
        )
    }
    async fn interact(&self, who: Caller, s: String, id: String, q: Input) -> Result<Reply> {
        ensure!(
            self.owns_session(who.clone(), &s)
                && !self.db.needs_review()
                && self.registration(&s)?.provider != "claude",
            "unavailable"
        );
        let Some(w) = self.db.read_with(|tx| load(tx, &s, &id))? else {
            return Ok(refused(Code::NOT_FOUND, "unknown_widget"));
        };
        if w.closed {
            return Ok(refused(Code::CONFLICT, "closed"));
        }
        if w.revision != q.revision {
            return Ok((
                Code::CONFLICT,
                Json(json!({"code":"stale","current":w.revision})),
            ));
        }
        let d =
            match interactions::decide(&w.document, &w.handle, w.revision, &q.node_id, &q.values) {
                Ok(d) => d,
                Err(e) => {
                    return Ok((
                        Code::UNPROCESSABLE_ENTITY,
                        Json(json!({"code":e.code,"message":e.message})),
                    ));
                }
            };
        let hash = format!("{:x}", Sha256::digest(d.message.as_bytes()));
        let mut preview = json!({"message":d.message,"message_sha256":hash,"labels":d.labels});
        let Some(confirmed) = q.message_sha256 else {
            return Ok((Code::OK, Json(preview)));
        };
        if confirmed != hash {
            preview["code"] = json!("changed");
            return Ok((Code::CONFLICT, Json(preview)));
        }
        let cmid = interactions::decision_cmid(&s, &id, q.revision, &d);
        let sent = || {
            (
                Code::OK,
                Json(json!({"status":"sent","cmid":cmid,"message":d.message,"labels":d.labels})),
            )
        };
        if w.decisions.iter().any(|r| r.cmid == cmid) {
            return Ok(sent());
        }
        if w.decisions
            .iter()
            .any(|r| r.active && r.group_key == d.group_key)
        {
            return Ok(refused(Code::CONFLICT, "decided"));
        }
        let click = Click {
            session: s.clone(),
            id: id.clone(),
            revision: q.revision,
            node: q.node_id,
            values: q.values,
            cmid: cmid.clone(),
        };
        let req = Request::Prompt(Prompt {
            wrap: None,
            held: None,
            pause_mark: None,
            own_holds: None,
            content: None,
            tag: PromptTag::Prompt,
            operation: cmid.clone(),
            session: s.clone(),
            text: d.message.clone(),
            after_stop: None,
            front: None,
            draft: None,
        });
        // Use normal person admission. Only a decision stored with its prompt is an acknowledgement.
        let _ = CLICK.scope(click, self.execute(who, req)).await;
        ensure!(
            self.db
                .read_with(|tx| load(tx, &s, &id))?
                .is_some_and(|w| w.decisions.iter().any(|r| r.cmid == cmid)),
            "not accepted"
        );
        Ok(sent())
    }
}
