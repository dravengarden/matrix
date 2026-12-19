use std::{future::Future, sync::Arc};

use cowboy::analytical_query::{enum_filter, filter_hash};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::server::{
    AppState, AuthenticatedProductRequest, HeaderMap, IntoResponse, Query, Response, Store, Uri,
};

use super::{
    Budget, Detail, EVALS_READ, Failure, Flight, FlightKey, ReadSnapshot, Scope, follow, no_store,
};
use crate::server::evals::registry::{self, MetricRegistry};

macro_rules! params {
    ($($name:ident : $ty:ty),* $(,)?) => {
        #[derive(Default, serde::Deserialize)]
        #[serde(default, deny_unknown_fields)]
        struct Params {
            window: Option<String>,
            from_ms: Option<String>,
            to_ms: Option<String>,
            detail: $crate::server::evals::query::Detail,
            provider: Option<String>,
            model: Option<String>,
            execution_mode: Option<String>,
            session_origin: Option<String>,
            account_id: Option<String>,
            machine_id: Option<String>,
            $($name: $ty),*
        }

        impl Params {
            fn time(&self) -> cowboy::analytical_query::TimeRangeQuery<'_> {
                cowboy::analytical_query::TimeRangeQuery {
                    window: self.window.as_deref(),
                    from_ms: self.from_ms.as_deref(),
                    to_ms: self.to_ms.as_deref(),
                }
            }

            fn filters(&self) -> Result<$crate::server::evals::query::Filters, &'static str> {
                use $crate::server::evals::query::{Filters, RawFilters};
                Filters::parse(RawFilters {
                    provider: self.provider.clone(),
                    model: self.model.clone(),
                    execution_mode: self.execution_mode.clone(),
                    session_origin: self.session_origin.clone(),
                    account_id: self.account_id.clone(),
                    machine_id: self.machine_id.clone(),
                })
            }
        }
    };
}
pub(in crate::server::evals) use params;

macro_rules! route {
    ($handler:ident, $query:ty) => {
        pub async fn $handler(
            $crate::server::State(state): $crate::server::State<
                std::sync::Arc<$crate::server::AppState>,
            >,
            authenticated: Option<
                $crate::server::Extension<$crate::server::AuthenticatedProductRequest>,
            >,
            headers: $crate::server::HeaderMap,
            uri: $crate::server::Uri,
        ) -> $crate::server::Response {
            $crate::server::evals::query::serve::<$query>(
                state,
                authenticated.map(|auth| auth.0),
                &headers,
                &uri,
            )
            .await
        }
    };
}
pub(in crate::server::evals) use route;

pub(in crate::server::evals) struct Context<'a> {
    pub store: &'a Store,
    pub state: &'a AppState,
    pub registry: &'a MetricRegistry,
    pub scope: &'a Scope,
    pub snapshot: &'a mut ReadSnapshot,
    pub budget: Budget,
    pub now: i64,
}

impl Context<'_> {
    pub fn watermark(&self) -> i64 {
        self.snapshot.complete_through_ms
    }
}

pub(in crate::server::evals) trait ReadQuery: Sized + Send {
    type Params: DeserializeOwned;
    const NAME: &'static str;

    fn prepare(raw: Self::Params, registry: &MetricRegistry, now: i64) -> Result<Self, Failure>;
    fn fingerprint(&self) -> u64;
    fn window(&self) -> &super::Window;
    fn echo_windows(&self) -> Vec<(&'static str, Value)> {
        vec![("window", json!(self.window()))]
    }
    fn compute<'a>(
        self,
        ctx: &'a mut Context<'_>,
    ) -> std::pin::Pin<Box<dyn Future<Output = Result<Value, Failure>> + Send + 'a>>;
}

pub(in crate::server::evals) async fn serve<Q: ReadQuery>(
    state: Arc<AppState>,
    auth: Option<AuthenticatedProductRequest>,
    headers: &HeaderMap,
    uri: &Uri,
) -> Response {
    let response = match Scope::authorize(&state, auth, headers) {
        Ok(scope) => match read::<Q>(&state, &scope, uri).await {
            Ok(body) => axum::Json(body).into_response(),
            Err(error) => error.into_response(),
        },
        Err(status) => status.into_response(),
    };
    no_store(response)
}

async fn read<Q: ReadQuery>(state: &AppState, scope: &Scope, uri: &Uri) -> Result<Value, Failure> {
    let store = state.store.as_ref().ok_or(Failure::Unavailable)?;
    if !store.evals_mode().enabled() {
        return Err(Failure::Off);
    }
    let now = chrono::Utc::now().timestamp_millis();
    let registry = registry::snapshot(state);
    let Ok(Query(raw)) = Query::<Q::Params>::try_from_uri(uri) else {
        return Err("invalid evals query; see the action's parameter schema".into());
    };
    let query = Q::prepare(raw, &registry, now)?;
    let echo = query.echo_windows();
    let mut snapshot = ReadSnapshot::begin(state, scope).await?;
    let key = FlightKey {
        scope: (
            Arc::as_ptr(&state.plugin_catalog) as usize,
            scope.fingerprint(),
        ),
        query: filter_hash(&(Q::NAME, query.fingerprint())),
        registry_digest: registry.digest.clone(),
        complete_through_ms: snapshot.complete_through_ms,
    };
    let page = match EVALS_READ.join(key) {
        Flight::Lead(leader) => {
            let budget = Budget::new(snapshot.deadline);
            let mut ctx = Context {
                store,
                state,
                registry: &registry,
                scope,
                snapshot: &mut snapshot,
                budget,
                now,
            };
            leader.publish(query.compute(&mut ctx).await)?
        }
        Flight::Follow(receiver) => {
            let deadline = snapshot.deadline;
            drop(snapshot);
            follow(deadline, receiver).await?
        }
    };
    let mut body = (*page).clone();
    body["resolved_query"]["as_of_ms"] = json!(now);
    for (field, window) in echo {
        body["resolved_query"][field] = window;
    }
    Ok(body)
}

pub(in crate::server::evals) fn includes(
    raw: Option<&str>,
    supported: &[&str],
    default: &[&str],
) -> Result<std::collections::BTreeSet<String>, Failure> {
    match raw {
        None => Ok(default.iter().map(|item| (*item).to_owned()).collect()),
        Some(raw) => Ok(enum_filter(Some(raw), supported, "invalid evals include")?
            .unwrap_or_else(|| supported.iter().map(|item| (*item).to_owned()).collect())),
    }
}

/// Trim already selected trailing items. The callback can also update a
/// continuation built from the last row still present.
pub(in crate::server::evals) fn cap(
    mut body: Value,
    detail: Detail,
    mut trim: impl FnMut(&mut Value) -> bool,
) -> Value {
    while serde_json::to_vec(&body)
        .expect("serializable eval response")
        .len()
        > detail.byte_limit()
    {
        if !trim(&mut body) {
            break;
        }
    }
    body
}

pub(in crate::server::evals) fn omit(body: &mut Value, field: &str, count: usize) {
    let previous = body["omitted"][field].as_u64().unwrap_or(0);
    body["omitted"][field] = json!(previous + count as u64);
}

pub(in crate::server::evals) fn trim_array(body: &mut Value, field: &str) -> bool {
    let removed = body[field].as_array_mut().and_then(Vec::pop).is_some();
    if removed {
        omit(body, field, 1);
    }
    removed
}

pub(in crate::server::evals) fn trim_covered(body: &mut Value) -> bool {
    let removed = body["resolved_query"]["covered"]
        .as_array_mut()
        .and_then(Vec::pop)
        .is_some();
    if removed {
        omit(body, "covered", 1);
    }
    removed
}

impl Context<'_> {
    pub fn resolved(
        &self,
        window: &super::Window,
        tier: &str,
        filters: &super::Filters,
        detail: Detail,
        packs: impl IntoIterator<Item = impl AsRef<str>>,
    ) -> Value {
        let packs: std::collections::BTreeSet<String> = packs
            .into_iter()
            .map(|pack| pack.as_ref().to_owned())
            .collect();
        super::ResolvedQuery {
            window: window.range.clone(),
            aligned: window.aligned,
            tier,
            filters,
            detail,
            registry: self.registry,
            packs: packs
                .iter()
                .filter_map(|pack| self.registry.packs.get(pack))
                .collect(),
            complete_through_ms: self.watermark(),
        }
        .body(self.now)
    }

    pub async fn cover(
        &mut self,
        families: &[crate::store::eval_facts::Family],
        window: super::Bounds,
    ) -> Result<super::Coverage, Failure> {
        super::Coverage::read(self.store, self.snapshot, families, window).await
    }

    pub async fn scan(&mut self, plan: super::ScanPlan) -> Result<super::Data, Failure> {
        plan.read(self.store, self.snapshot, &mut self.budget).await
    }
}
