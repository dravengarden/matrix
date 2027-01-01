//! The routes of the page, for what a session may ask in the name of its owner.
//! The old service answered its control operations the same way. Each operation
//! names one route in `service-mcp`; a session never chooses a path itself.
//!
//! No browser stands behind such a request. A route that wants a recent sign-in
//! or the browser refuses it, so a session can never do what only a person may.
use super::{http::Caller, mcp::Machines};
use anyhow::{Result, bail};
use axum::{
    Extension, Router,
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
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
    /// What the page would answer `owner`. Only an error says nothing about
    /// what became of a change.
    pub async fn page(&self, owner: &str, ask: Ask) -> Result<(StatusCode, Value)> {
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
        let status = response.status();
        let bytes = to_bytes(response.into_body(), MOST).await?;
        let value = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes)
                .unwrap_or_else(|_| String::from_utf8_lossy(&bytes).into_owned().into())
        };
        Ok((status, value))
    }
}
