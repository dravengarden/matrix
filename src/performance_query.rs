//! The Controller-local Trace/Perf read service. HTTP and Matrix MCP share the
//! same request parser, authority boundary, source budgets and projection.
mod admission;
mod evidence;
mod page;
pub(crate) mod request;
#[cfg(test)]
mod tests;
mod traces;

pub use page::{Availability, Page};
pub use request::{Kind, MAX_QUERY_BYTES, Query};

use crate::core::Hub;
use crate::logs::SqliteStore;
use crate::observability_overview::PrincipalScope;
use crate::store::Store;
use crate::ui_logs::UiLogs;
use admission::Admission;
use evidence::Evidence;
use page::{Cursors, Target, local_resource_availability};
use request::{LOCAL, ResolvedQuery};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

const SOURCE_DEADLINE: Duration = Duration::from_millis(1_500);
const PAGE_DEADLINE: Duration = Duration::from_secs(3);
const MAX_TARGETS: usize = 8;

#[derive(Clone)]
pub struct Sources {
    pub frontend: Option<SqliteStore>,
    pub frontend_pilot_scope: &'static str,
    pub logs: Option<PathBuf>,
    pub ui_logs: UiLogs,
    pub store: Option<Store>,
    pub hub: Hub,
    pub connected_machines: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Invalid(&'static str),
    Busy,
    NotFound,
    CursorExpired,
    Unavailable,
    Deadline,
    ReadFailed,
    ResponseBudget,
}

impl Error {
    pub const fn reason(self) -> &'static str {
        match self {
            Self::Invalid(reason) => reason,
            Self::Busy => "observability readers busy; retry after 2s",
            Self::NotFound => "scope unavailable",
            Self::CursorExpired => "cursor expired or unavailable; restart the query",
            Self::Unavailable => "retained evidence unavailable",
            Self::Deadline => "Trace/Perf query deadline exceeded; narrow the query",
            Self::ReadFailed => "retained evidence reader failed",
            Self::ResponseBudget => "response budget exhausted; narrow the query",
        }
    }
}

#[derive(Clone)]
pub struct Reader {
    inner: Arc<Inner>,
}

struct Inner {
    admission: Admission,
    local: Arc<Semaphore>,
    cursors: Cursors,
}

impl Default for Reader {
    fn default() -> Self {
        Self {
            inner: Arc::new(Inner {
                admission: Admission::default(),
                local: Arc::new(Semaphore::new(1)),
                cursors: Cursors::default(),
            }),
        }
    }
}

struct CancelOnDrop(Arc<AtomicBool>);
impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

impl Reader {
    pub async fn read(
        &self,
        sources: Sources,
        scope: PrincipalScope,
        caller: String,
        query: Query,
    ) -> Result<Arc<Page>, Error> {
        let started = Instant::now();
        let permit = self
            .inner
            .admission
            .try_admit(&caller, started)
            .ok_or(Error::Busy)?;
        if let Some(cursor) = query.continuation().map_err(Error::Invalid)? {
            let (page, proofs) = self
                .inner
                .cursors
                .replay(&caller, query.kind, cursor)
                .ok_or(Error::CursorExpired)?;
            if !traces::permits_proofs(&sources.hub, &scope, &proofs) {
                return Err(Error::CursorExpired);
            }
            return Ok(page);
        }
        let observed_at_ms = crate::logs::now_ms();
        let resolved = query.resolve(observed_at_ms).map_err(Error::Invalid)?;
        let visibility = session_proof(&sources.hub, &scope, resolved.session_id.as_deref())?;
        let local = self.local_permit(&resolved)?;
        let cancelled = Arc::new(AtomicBool::new(false));
        let _cancel = CancelOnDrop(Arc::clone(&cancelled));
        let reader = self.clone();
        let job = tokio::spawn(async move {
            // Permits remain charged through the actual read, including
            // filesystem/SQL work whose caller timed out or disconnected.
            let _permit = permit;
            let state = Work {
                sources,
                scope,
                caller,
                resolved,
                visibility,
                observed_at_ms,
                started,
                _local: local,
            };
            reader.collect(state, cancelled).await
        });
        let Ok(completed) =
            tokio::time::timeout(PAGE_DEADLINE.saturating_sub(started.elapsed()), job).await
        else {
            return Err(Error::Deadline);
        };
        completed.map_err(read_task_error)?
    }

    fn local_permit(&self, query: &ResolvedQuery) -> Result<Option<OwnedSemaphorePermit>, Error> {
        let local = query.machines.is_empty() || query.machines.iter().any(|id| id == LOCAL);
        if local
            && query.kind != Kind::Catalog
            && !query.population.resource()
            && query.unsupported.is_none()
        {
            Ok(Some(
                Arc::clone(&self.inner.local)
                    .try_acquire_owned()
                    .map_err(|error| match error {
                        tokio::sync::TryAcquireError::NoPermits => Error::Busy,
                        tokio::sync::TryAcquireError::Closed => Error::Unavailable,
                    })?,
            ))
        } else {
            Ok(None)
        }
    }

    async fn collect(&self, work: Work, cancelled: Arc<AtomicBool>) -> Result<Arc<Page>, Error> {
        let (mut targets, omitted_targets) = targets(&work.resolved, &work.sources).await?;
        let local = targets.iter().any(|target| target.id == LOCAL);
        let mut evidence = read_evidence(&work, local, Arc::clone(&cancelled)).await?;
        if let Some(proof) = work.visibility {
            evidence.proofs.push(proof);
        }
        if !traces::permits_proofs(&work.sources.hub, &work.scope, &evidence.proofs) {
            return Err(Error::NotFound);
        }
        if cancelled.load(Ordering::Relaxed) {
            return Err(Error::Unavailable);
        }
        if let Some(target) = targets.iter_mut().find(|target| target.id == LOCAL) {
            target.scan = evidence.coverage.scan;
            if evidence.coverage.scan == "unavailable" {
                target.availability = Availability::Unavailable;
                target.reason = evidence.coverage.issues.first().copied();
            }
        }
        let allow_cursor = evidence.can_continue && omitted_targets == 0 && targets.len() == 1;
        let page = Page {
            schema: "matrix.observability.perf/v1",
            resolved_query: work.resolved,
            observed_at_ms: work.observed_at_ms,
            targets,
            omitted_targets,
            coverage: evidence.coverage,
            providers: local_resource_availability(),
            result: evidence.payload,
            omitted_rows: evidence.omitted,
            next_cursor: None,
        };
        self.inner
            .cursors
            .fit(
                page,
                &work.caller,
                Arc::new(evidence.proofs),
                allow_cursor,
                work.started,
            )
            .map(Arc::new)
            .ok_or(Error::ResponseBudget)
    }
}

async fn read_evidence(
    work: &Work,
    local: bool,
    cancelled: Arc<AtomicBool>,
) -> Result<Evidence, Error> {
    let query = &work.resolved;
    if query.kind == Kind::Catalog {
        return Ok(evidence::catalog(query, &work.sources));
    }
    if !local {
        return Ok(Evidence::unavailable("remote_read_unsupported"));
    }
    if query.population.resource() {
        return Ok(Evidence::unavailable("resource_provider_not_installed"));
    }
    if let Some(reason) = query.unsupported {
        return Ok(Evidence::unavailable(reason));
    }
    if query.session_id.is_some() && work.visibility.is_none() {
        return Ok(Evidence::unavailable("session_scope_not_retained"));
    }
    let deadline = work.started + SOURCE_DEADLINE;
    if evidence::is_incident_query(query) {
        let window = query.window.ok_or(Error::Invalid("time range required"))?;
        let result = evidence::incidents(query, window, &work.sources, &work.scope).await;
        return Ok(if Instant::now() >= deadline {
            Evidence::unavailable("incident_query_deadline")
        } else {
            result
        });
    }
    if evidence::is_anomaly_query(query) {
        let Some(window) = query.window else {
            return Ok(Evidence::unavailable("time_range_required"));
        };
        return Ok(evidence::anomalies(query, window, &work.sources, &work.scope, deadline).await);
    }
    let sources = work.sources.clone();
    let scope = work.scope.clone();
    let query = query.clone();
    // Await the blocking owner before dropping the read permit.
    tokio::task::spawn_blocking(move || {
        evidence::local(&query, &sources, &scope, deadline, cancelled)
    })
    .await
    .map_err(read_task_error)
}

fn read_task_error(error: tokio::task::JoinError) -> Error {
    if error.is_cancelled() {
        Error::Unavailable
    } else {
        Error::ReadFailed
    }
}

struct Work {
    sources: Sources,
    scope: PrincipalScope,
    caller: String,
    resolved: ResolvedQuery,
    visibility: Option<crate::trace_evidence::TraceSession>,
    observed_at_ms: i64,
    started: Instant,
    _local: Option<OwnedSemaphorePermit>,
}

fn session_proof(
    hub: &Hub,
    scope: &PrincipalScope,
    id: Option<&str>,
) -> Result<Option<crate::trace_evidence::TraceSession>, Error> {
    let Some(id) = id else { return Ok(None) };
    let info = hub.session_info(id).ok_or(Error::NotFound)?;
    if info.meta.closing || info.meta.trashed_at_ms.is_some() {
        return Err(Error::NotFound);
    }
    if let PrincipalScope::Product(owner) = scope
        && info.meta.owner_user_id.as_ref() != Some(owner)
    {
        return Err(Error::NotFound);
    }
    Ok(hub.retained_trace_session(id))
}

async fn targets(query: &ResolvedQuery, sources: &Sources) -> Result<(Vec<Target>, usize), Error> {
    let local = || Target {
        id: LOCAL.into(),
        availability: Availability::Available,
        scan: "unverified",
        reason: None,
    };
    if query.kind != Kind::Catalog && (query.machines.is_empty() || query.machines == [LOCAL]) {
        return Ok((vec![local()], 0));
    }
    let mut known = sources.connected_machines.clone();
    let registry = if let Some(store) = &sources.store {
        store.list_machines().await.ok()
    } else {
        None
    };
    if let Some(registry) = &registry {
        known.extend(
            registry
                .iter()
                .filter(|machine| !machine.revoked)
                .map(|machine| machine.id.clone()),
        );
    }
    known.sort_unstable();
    known.dedup();
    known.retain(|id| id != LOCAL && request::valid_machine_id(id));
    let mut ids = if query.machines.is_empty() {
        let mut ids = vec![LOCAL.into()];
        ids.extend(known.iter().cloned());
        ids
    } else {
        query.machines.clone()
    };
    let omitted = ids.len().saturating_sub(MAX_TARGETS);
    ids.truncate(MAX_TARGETS);
    let mut targets = Vec::with_capacity(ids.len());
    for id in ids {
        if id == LOCAL {
            targets.push(local());
        } else {
            let (availability, reason) = if sources.connected_machines.contains(&id) {
                (Availability::Unsupported, "negotiated_reader_unavailable")
            } else if known.binary_search(&id).is_ok() {
                (Availability::Offline, "machine_offline")
            } else if registry.is_none() {
                (Availability::Unavailable, "machine_inventory_unavailable")
            } else {
                return Err(Error::NotFound);
            };
            targets.push(Target {
                id,
                availability,
                scan: "unavailable",
                reason: Some(reason),
            });
        }
    }
    Ok((targets, omitted))
}
