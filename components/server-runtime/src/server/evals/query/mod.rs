//! Shared HTTP and query contracts of the Evals reads. The numbers come from
//! Vela; the ledger only says what Vela does not have yet.

#[cfg(target_os = "linux")]
pub(super) use estimate::observation;
mod admission;
mod estimate;
mod filters;
mod http;
mod scan;
mod sql;
mod time;

use cowboy::analytical_query::{BUSY_ERROR, ResolvedTimeRange};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::time::{Duration, Instant};

use crate::admin::AdminRole;
use crate::server::{
    AppState, AuthenticatedProductRequest, HeaderMap, IntoResponse, Json, ProductPrincipal,
    Response, StatusCode, header, require_admin_role,
};
use crate::store::eval_facts::EVAL_HOUR_MS;
use crate::vela::sql::{InvalidValue, Reader};

use super::registry::{MetricRegistry, PackGeneration};
use super::vela::LANE;

pub(super) use admission::{EVALS_READ, Flight, FlightKey, follow};
pub(super) use estimate::{
    Aggregate, Estimation, SideEstimate, Slice, compare, estimate, families,
};
pub(super) use filters::{Filters, RawFilters, validate_stratum};
pub(super) use http::{Context, ReadQuery, cap, includes, omit, params, route, serve, trim_array};
pub(super) use scan::{Budget, Data, partial};
pub(super) use sql::{Anchor, Scan, matching_sessions};
pub(super) use time::{Bounds, Window};

/// Vela has the facts of this many days.
pub(super) const MAX_DAYS: i64 = 365;
pub(super) const POINT_LIMIT: usize = 262_144;
pub(super) const DEADLINE: Duration = Duration::from_secs(15);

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

/// What the ledger knows about the facts in Vela.
pub(super) struct Horizon {
    /// Vela has all facts of the closed hours before this.
    pub complete_through_ms: i64,
    pub anchor: Option<Anchor>,
}

impl Horizon {
    pub async fn read(state: &AppState, now: i64, deadline: Instant) -> Result<Self, Failure> {
        let store = state.store.as_ref().ok_or(Failure::Unavailable)?;
        let work = async {
            let unsent = store.eval_unsent_facts(LANE).await?;
            anyhow::Ok((unsent, store.eval_sent_fact(LANE, now).await?))
        };
        let Ok(result) = tokio::time::timeout_at(deadline, work).await else {
            return Err(Failure::Unavailable);
        };
        let (unsent, anchor) = result.map_err(Failure::storage)?;
        let until = unsent.oldest_observed_ms.map_or(now, |at| at.min(now));
        Ok(Self {
            complete_through_ms: time::round_down(until, EVAL_HOUR_MS),
            anchor: anchor.map(|(fact_id, observed_at_ms)| Anchor {
                fact_id,
                observed_at_ms,
            }),
        })
    }
}

pub(super) fn reader(state: &AppState) -> Result<&Reader, Failure> {
    state.evals.reader().ok_or(Failure::VELA_NOT_CONFIGURED)
}

pub(super) struct ResolvedQuery<'a> {
    pub window: ResolvedTimeRange,
    pub aligned: bool,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Failure {
    Invalid(&'static str),
    Off,
    Busy,
    Unavailable,
    Vela(&'static str),
}

impl Failure {
    pub const VELA_NOT_CONFIGURED: Self = Self::Vela("evals_vela_not_configured");
    pub const VELA_UNAVAILABLE: Self = Self::Vela("evals_vela_unavailable");
    pub const VELA_TIMEOUT: Self = Self::Vela("evals_vela_timeout");
    pub const VELA_INCOMPLETE: Self = Self::Vela("evals_vela_incomplete");
    pub const VELA_TOO_MUCH: Self = Self::Vela("evals_vela_too_much");

    pub fn code(self) -> &'static str {
        match self {
            Self::Invalid(code) | Self::Vela(code) => code,
            Self::Off => "evals_off",
            Self::Busy => BUSY_ERROR,
            Self::Unavailable => "store_unavailable",
        }
    }

    pub fn storage(error: anyhow::Error) -> Self {
        tracing::warn!(%error, "evals ledger read failed");
        Self::Unavailable
    }
}

impl From<&'static str> for Failure {
    fn from(error: &'static str) -> Self {
        Self::Invalid(error)
    }
}

impl From<InvalidValue> for Failure {
    fn from(_: InvalidValue) -> Self {
        Self::Invalid("invalid value in evals query")
    }
}

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        let status = match self {
            Self::Invalid(_) => StatusCode::BAD_REQUEST,
            Self::Off => StatusCode::CONFLICT,
            Self::Busy => StatusCode::TOO_MANY_REQUESTS,
            Self::Unavailable | Self::Vela(_) => StatusCode::SERVICE_UNAVAILABLE,
        };
        let mut response = (status, Json(json!({"error": self.code()}))).into_response();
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
mod real_tests;
#[cfg(test)]
pub(super) mod tests;
