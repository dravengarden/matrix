use std::{collections::BTreeMap, sync::Arc};

use cowboy::analytical_query::{enum_filter, filter_hash};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio::time::Instant;

use crate::server::{
    AppState, AuthenticatedProductRequest, HeaderMap, IntoResponse, Query, Response, Uri,
};

use super::{
    Anchor, Budget, DEADLINE, Data, Detail, EVALS_READ, Failure, Flight, FlightKey, Horizon, Scan,
    Scope, follow, no_store, reader,
};
use crate::server::evals::registry::{self, MetricRegistry};
use crate::vela::sql::Reader;

macro_rules! params {
    ($($name:ident : $ty:ty),* $(,)?) => {
        #[derive(Default, serde::Deserialize)]
        #[serde(default, deny_unknown_fields)]
        pub(in crate::server::evals) struct Params {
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

pub(in crate::server::evals) struct Context {
    #[cfg(target_os = "linux")]
    pub observation: Option<super::observation::Observation>,
    pub registry: Arc<MetricRegistry>,
    pub scope: u64,
    pub budget: Budget,
    pub now: i64,
    pub complete_through_ms: i64,
    /// When each projector last ran.
    pub projectors: BTreeMap<String, i64>,
}

#[cfg(target_os = "linux")]
impl Context {
    pub fn take_comparison(&mut self) -> Option<super::observation::Observation> {
        let obs = self.observation.take()?;
        // The worker can reproduce the point limit, but has no query clock.
        if self.budget.timed_out() {
            obs.unavailable("rust_timeout");
            return None;
        }
        Some(obs)
    }
}

/// A read has two parts: what it needs from Vela, and the response from that.
pub(in crate::server::evals) trait ReadQuery:
    Sized + Send + 'static
{
    type Params: DeserializeOwned;
    const NAME: &'static str;

    fn prepare(raw: Self::Params, registry: &MetricRegistry, now: i64) -> Result<Self, Failure>;
    fn fingerprint(&self) -> u64;
    fn window(&self) -> &super::Window;
    fn echo_windows(&self) -> Vec<(&'static str, Value)> {
        vec![("window", json!(self.window()))]
    }
    fn scan(&self, ctx: &Context) -> Result<Scan, Failure>;
    /// Runs on a thread for blocking work, as the statistics take time.
    fn render(self, ctx: &mut Context, data: &Data) -> Result<Value, Failure>;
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
    let deadline = Instant::now() + DEADLINE;
    let horizon = Horizon::read(state, now, deadline).await?;
    let scope_key = (
        Arc::as_ptr(&state.plugin_catalog) as usize,
        scope.fingerprint(),
    );
    let key = FlightKey {
        scope: scope_key,
        query: filter_hash(&(Q::NAME, query.fingerprint())),
        registry_digest: registry.digest.clone(),
        complete_through_ms: horizon.complete_through_ms,
    };
    let page = match EVALS_READ.join(key) {
        Flight::Ready(page) => page,
        Flight::Follow(receiver) => follow(deadline, receiver).await?,
        Flight::Lead(leader) => {
            let result = async {
                let _permit = EVALS_READ.admit(scope_key).await?;
                let ctx = Context {
                    #[cfg(target_os = "linux")]
                    observation: state.evals.observe(
                        scope,
                        now,
                        Q::NAME.strip_prefix("evals.").unwrap_or(Q::NAME),
                    ),
                    registry,
                    scope: scope.fingerprint(),
                    budget: Budget::new(deadline),
                    now,
                    complete_through_ms: horizon.complete_through_ms,
                    projectors: store
                        .eval_projector_updates()
                        .await
                        .map_err(Failure::storage)?,
                };
                compute(
                    query,
                    ctx,
                    reader(state)?,
                    horizon.anchor.as_ref(),
                    deadline,
                )
                .await
            };
            leader.publish(result.await)?
        }
    };
    let mut body = (*page).clone();
    for (field, window) in echo {
        body["resolved_query"][field] = window;
    }
    Ok(body)
}

pub(super) async fn compute<Q: ReadQuery>(
    query: Q,
    mut ctx: Context,
    vela: &Reader,
    anchor: Option<&Anchor>,
    deadline: Instant,
) -> Result<Value, Failure> {
    let scan = query.scan(&ctx)?;
    let data = Data::read(scan, vela, anchor, deadline).await?;
    tokio::task::spawn_blocking(move || query.render(&mut ctx, &data))
        .await
        .map_err(|error| {
            tracing::error!(%error, "evals read failed");
            Failure::Unavailable
        })?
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

impl Context {
    pub fn resolved(
        &self,
        window: &super::Window,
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
            filters,
            detail,
            registry: &self.registry,
            packs: packs
                .iter()
                .filter_map(|pack| self.registry.packs.get(pack))
                .collect(),
            complete_through_ms: self.complete_through_ms,
        }
        .body(self.now)
    }
}
