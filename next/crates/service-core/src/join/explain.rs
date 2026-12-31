//! Resolve the page's "latest completed" fork request. The ordinary fork
//! command still checks the message and creates exactly one copy. This
//! read creates no session and never submits a prompt.
use super::*;
use axum::{Extension, Json, Router, http::StatusCode, routing::post};
use rusqlite::OptionalExtension;

impl Joined {
    pub(crate) fn explain_routes(&self, enabled: bool) -> Router {
        if !enabled {
            return Router::new();
        }
        let service = self.clone();
        Router::new().route(
            "/v1/repository/explain",
            post(
                move |Extension(who): Extension<Caller>, Json(q): Json<ExplainAsk>| async move {
                    tokio::task::spawn_blocking(move || service.explain_point(who, q))
                        .await
                        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
                        .map(Json)
                        .map_err(|_| StatusCode::CONFLICT)
                },
            ),
        )
    }

    fn explain_point(&self, who: Caller, q: ExplainAsk) -> Result<ExplainPoint> {
        let place = self
            .place(who.clone(), &q.session, |o| &o.repository)?
            .context("repository unavailable")?;
        let reg = self.registration(&q.session)?;
        ensure!(
            self.offers.fork && self.provider_kinds.get(&reg.digest) == Some(&ProviderKind::Codex),
            "fork unavailable"
        );
        if let Some(id) = &q.reuse {
            ensure!(self.owns_session(who, id), "person required");
        }
        self.db.read_with(|tx| {
            ensure!(
                manage::trashed(tx, &q.session)?.is_none(),
                "source in trash"
            );
            let (message, before, _) =
                fork::point(tx, &q.session, None, None)?.context("no finished turn")?;
            let mut reuse = None;
            if let Some(id) = &q.reuse {
                let stored: Option<(String, u64, String)> = tx
                    .query_row(
                        "SELECT source,before,thread FROM service_forks WHERE session=?",
                        [id],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()?;
                if let Some((source, end, thread)) = stored
                    && source == q.session
                    && end == before
                    && machine::view(tx, &source)?
                        .as_ref()
                        .and_then(|v| v.thread_id())
                        == Some(thread.as_str())
                    && clearing::position(tx, id)? == 0
                    && manage::trashed(tx, id)?.is_none()
                    && Self::place_in(tx, id, &self.offers.repository)?
                        .is_some_and(|p| p.machine == place.machine)
                {
                    reuse = Some(id.clone());
                }
            }
            Ok(ExplainPoint { message, reuse })
        })
    }
}
