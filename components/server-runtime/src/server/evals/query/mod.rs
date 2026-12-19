//! Shared HTTP and query contracts for the Evals ledger readers.

mod admission;
mod estimate;
mod filters;
mod http;
mod markers;
mod scan;
mod time;

use std::sync::Arc;

use cowboy::analytical_query::{BUSY_ERROR, ResolvedTimeRange};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::time::{Duration, Instant};

use crate::admin::AdminRole;
use crate::server::{
    AppState, AuthenticatedProductRequest, HeaderMap, IntoResponse, Json, ProductPrincipal,
    Response, StatusCode, header, require_admin_role,
};
use crate::store::eval_facts::EvalReadSnapshot;

use super::registry::{MetricRegistry, PackGeneration};

pub(super) use admission::{EVALS_READ, Flight, FlightKey, follow};
pub(super) use estimate::{
    Aggregate, Estimation, SideEstimate, Slice, compare, estimate, families,
    session_identity_unavailable,
};
pub(super) use filters::{Filters, RawFilters, validate_stratum};
pub(super) use http::{
    Context, ReadQuery, cap, includes, omit, params, route, serve, trim_array, trim_covered,
};
pub(super) use markers::{markers, plan_markers, raw_floor};
pub(super) use scan::{Budget, Coverage, Data, ScanPlan, Tier, partial};
pub(super) use time::{Bounds, Window};

pub(super) const POINT_LIMIT: usize = 65_536;
const DEADLINE: Duration = Duration::from_millis(1_500);

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Detail {
    #[default]
    Compact,
    Full,
}

impl Detail {
    pub fn byte_limit(self) -> usize {
        match self {
            Self::Compact => 10 * 1024,
            Self::Full => 256 * 1024,
        }
    }
}

pub(super) enum Scope {
    Product(ProductPrincipal),
    Admin(String),
}

impl Scope {
    pub fn authorize(
        state: &AppState,
        auth: Option<AuthenticatedProductRequest>,
        headers: &HeaderMap,
    ) -> Result<Self, StatusCode> {
        if let Some(auth) = auth {
            return auth
                .principal
                .can_reorder()
                .then_some(Self::Product(auth.principal))
                .ok_or(StatusCode::FORBIDDEN);
        }
        require_admin_role(&state.hub, headers, AdminRole::Operator)
            .map(|principal| Self::Admin(principal.account))
    }

    pub fn fingerprint(&self) -> u64 {
        use cowboy::analytical_query::filter_hash;
        match self {
            Self::Product(principal) => {
                filter_hash(&("product", &principal.user_id, principal.role))
            }
            Self::Admin(account) => filter_hash(&("admin", account)),
        }
    }
}

pub(super) struct ReadSnapshot {
    pub ledger: EvalReadSnapshot,
    pub complete_through_ms: i64,
    pub deadline: Instant,
    _permit: tokio::sync::SemaphorePermit<'static>,
}

impl ReadSnapshot {
    pub async fn begin(state: &AppState, scope: &Scope) -> Result<Self, Failure> {
        let deadline = Instant::now() + DEADLINE;
        let store = state.store.as_ref().ok_or(Failure::Unavailable)?;
        let permit = EVALS_READ
            .admit((
                Arc::as_ptr(&state.plugin_catalog) as usize,
                scope.fingerprint(),
            ))
            .await?;
        let result = tokio::time::timeout_at(deadline, async {
            let mut ledger = store.begin_eval_read_snapshot().await?;
            let through = store.eval_rollup_complete_through_ms(&mut ledger).await?;
            anyhow::Ok((ledger, through))
        })
        .await;
        let Ok(result) = result else {
            return Err(Failure::Unavailable);
        };
        let (ledger, complete_through_ms) = result.map_err(Failure::storage)?;
        Ok(Self {
            ledger,
            complete_through_ms,
            deadline,
            _permit: permit,
        })
    }
}

pub(super) struct ResolvedQuery<'a> {
    pub window: ResolvedTimeRange,
    pub aligned: bool,
    pub tier: &'a str,
    pub filters: &'a Filters,
    pub detail: Detail,
    pub registry: &'a MetricRegistry,
    pub packs: Vec<&'a PackGeneration>,
    pub complete_through_ms: i64,
}

impl ResolvedQuery<'_> {
    pub fn body(self, as_of_ms: i64) -> Value {
        let mut window = json!(self.window);
        window["aligned"] = json!(self.aligned);
        json!({
            "window": window,
            "tier": self.tier,
            "filters": self.filters,
            "detail": self.detail,
            "registry_digest": self.registry.digest,
            "engine_version": matrix_evals_stats::ENGINE_VERSION,
            "packs": self.packs,
            "as_of_ms": as_of_ms,
            "complete_through_ms": self.complete_through_ms,
        })
    }
}

#[derive(Debug, Clone, Copy)]
pub(super) enum Failure {
    Invalid(&'static str),
    Off,
    Busy,
    Unavailable,
}

impl Failure {
    pub fn storage(error: anyhow::Error) -> Self {
        tracing::warn!(%error, "evals snapshot read failed");
        Self::Unavailable
    }
}

impl From<&'static str> for Failure {
    fn from(error: &'static str) -> Self {
        Self::Invalid(error)
    }
}

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        let (status, code) = match self {
            Self::Invalid(code) => (StatusCode::BAD_REQUEST, code),
            Self::Off => (StatusCode::CONFLICT, "evals_off"),
            Self::Busy => (StatusCode::TOO_MANY_REQUESTS, BUSY_ERROR),
            Self::Unavailable => (StatusCode::SERVICE_UNAVAILABLE, "store_unavailable"),
        };
        let mut response = (status, Json(json!({"error": code}))).into_response();
        if matches!(self, Self::Busy) {
            response
                .headers_mut()
                .insert(header::RETRY_AFTER, "2".parse().unwrap());
        }
        response
    }
}

pub(super) fn no_store(mut response: Response) -> Response {
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
    );
    response
}

#[cfg(test)]
pub(super) mod tests;
