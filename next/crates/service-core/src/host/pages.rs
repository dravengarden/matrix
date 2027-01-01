//! The routes of the page, for what a session may ask in the name of its owner.
//! The old service answered its control operations the same way. Each operation
//! names one route in `service-mcp`; a session never chooses a path itself.
//!
//! No browser stands behind such a request. A route that wants a recent sign-in
//! or the browser refuses it, so a session can never do what only a person may.
use super::{http::Caller, mcp::Machines};
use anyhow::{Context as _, Result, bail};
use axum::{
    Extension, Router,
    body::{Body, to_bytes},
    http::{HeaderMap, Method, Request, StatusCode, header},
};
use serde_json::Value;
use std::sync::{Arc, Weak};
use tower::ServiceExt as _;

const MOST: usize = 16 * 1024 * 1024;

pub(super) struct Pages(Router);

/// A `GET` without a body, otherwise a `POST`.
pub struct Ask {
    pub path: String,
    pub body: Option<Value>,
    /// The newer fields that the answer may have.
    pub reads: &'static str,
    /// What the page says beside it, never a credential.
    pub headers: Vec<(&'static str, String)>,
}

impl Pages {
    /// The machines only know them, so that nothing keeps itself alive.
    pub(super) fn offer(api: &Router, machines: &Machines) -> Arc<Self> {
        let pages = Arc::new(Self(api.clone()));
        let _ = machines.pages.set(Arc::downgrade(&pages));
        pages
    }
}

impl Machines {
    /// Where the page shows this subagent now, if it can be stopped: the
    /// worker, the position and the slot.
    pub fn subagent(
        &self,
        root: &crate::join::Joined,
        session: &str,
        id: &str,
    ) -> Result<Option<(String, u64, u64)>> {
        let machine = root.machine_of(session)?.context("no Machine")?;
        let link = self.active_link(&machine).context("not connected")?;
        let worker = match link.activity_worker(session) {
            Ok(worker) => worker,
            Err(machine_link::Error::Stale) => return Ok(None),
            Err(_) => bail!("unavailable"),
        };
        let found = root.work_target(&worker, id)?;
        Ok(found.map(|(position, slot)| (worker.worker_epoch, position, slot)))
    }

    /// What the page would answer `owner`. Only an error says nothing about
    /// what became of a change.
    pub async fn page(&self, owner: &str, ask: Ask) -> Result<(StatusCode, Value)> {
        let (status, _, value) = self.page_with(owner, ask).await?;
        Ok((status, value))
    }

    /// The same with what the page says beside its answer.
    pub async fn page_with(&self, owner: &str, ask: Ask) -> Result<(StatusCode, HeaderMap, Value)> {
        let Some(pages) = self.pages.get().and_then(Weak::upgrade) else {
            bail!("the pages are not open")
        };
        let method = if ask.body.is_some() {
            Method::POST
        } else {
            Method::GET
        };
        let mut request = Request::builder().method(method).uri(ask.path);
        if !ask.reads.is_empty() {
            request = request.header(crate::http::READS, ask.reads);
        }
        for (name, value) in ask.headers {
            request = request.header(name, value);
        }
        let body = match ask.body {
            Some(body) => {
                request = request.header(header::CONTENT_TYPE, "application/json");
                Body::from(body.to_string())
            }
            None => Body::empty(),
        };
        let person = Caller::Person {
            subject: owner.to_owned(),
        };
        let routes = pages.0.clone().layer(Extension(person));
        let response = routes.oneshot(request.body(body)?).await?;
        let (status, headers) = (response.status(), response.headers().clone());
        let bytes = to_bytes(response.into_body(), MOST).await?;
        let value = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes)
                .unwrap_or_else(|_| String::from_utf8_lossy(&bytes).into_owned().into())
        };
        Ok((status, headers, value))
    }
}
