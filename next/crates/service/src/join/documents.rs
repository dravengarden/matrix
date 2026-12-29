//! Page the existing immutable message pins without reading any transcripts.
use super::*;
use axum::{Extension, Json, Router, http::StatusCode as Code, routing::post};

impl Joined {
    fn documents(&self, who: Caller, req: DocumentRead) -> Result<DocumentList> {
        let Caller::Person { subject } = who else {
            bail!("person required")
        };
        let person = Principal::Person(subject);
        self.db.read_with(|tx| {
            let mut stmt = tx.prepare(
                "SELECT p.rowid,p.session,p.metadata,p.id FROM message_pins p
                 WHERE json_extract(p.metadata,'$.unpinned') IS NOT TRUE AND p.rowid < ? AND (? OR NOT EXISTS
                    (SELECT 1 FROM service_trash t WHERE t.session=p.session))
                 ORDER BY p.rowid DESC LIMIT 129",
            )?;
            let mut rows =
                stmt.query((req.before.unwrap_or(9_007_199_254_740_991), req.trashed))?;
            let mut docs = Vec::new();
            let mut before = None;
            for _ in 0..128 {
                let Some(row) = rows.next()? else { break };
                before = Some(row.get(0)?);
                let session = row.get::<_, String>(1)?;
                let Some(reg) = Self::registration_in(tx, &session)? else {
                    continue;
                };
                if (reg.owner.signed_in() && reg.owner != person)
                    || (self.selected.is_some() && self.member(&reg).is_none())
                {
                    continue;
                }
                let doc: PinMeta = serde_json::from_str(&row.get::<_, String>(2)?)?;
                ensure!(
                    doc.session == session && doc.id == row.get::<_, String>(3)?,
                    "invalid pin"
                );
                docs.push(doc);
            }
            if rows.next()?.is_none() {
                before = None;
            }
            Ok(DocumentList { docs, before })
        })
    }

    pub(crate) fn document_routes(&self, enabled: bool) -> Router {
        if !enabled {
            return Router::new();
        }
        let reader = self.clone();
        Router::new().route(
            "/v1/documents",
            post(
                move |Extension(w): Extension<Caller>, Json(q): Json<DocumentRead>| async move {
                    tokio::task::spawn_blocking(move || reader.documents(w, q))
                        .await
                        .map_err(|_| Code::INTERNAL_SERVER_ERROR)?
                        .map(Json)
                        .map_err(|_| Code::CONFLICT)
                },
            ),
        )
    }
}
