//! Identifier-only exemplars: the visible sessions with matching facts.

use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
};

use cowboy::analytical_query::{
    CURSOR_ERROR, MIN_WINDOW_MS, ResolvedTimeRange, TimeRangeLimits, TimeRangeQuery, decode_cursor,
    encode_cursor, filter_hash,
};
use cowboy_plugin_sdk::EvalMetricTerm;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use tokio::time::Instant;

use crate::server::{
    AppState, AuthenticatedProductRequest, Extension, HeaderMap, IntoResponse, Query, Response,
    State, Uri, principal_can_see_session_meta,
};
use crate::store::eval_facts::{EVAL_DAY_MS, metric_registry::StratumVocabulary};
use crate::vela::sql::Reader;

use super::{
    query::{
        Anchor, Bounds, DEADLINE, Detail, EVALS_READ, Failure, Filters, Flight, FlightKey, Horizon,
        RawFilters, ResolvedQuery, Scope, follow, matching_sessions, no_store, reader,
    },
    registry::{self, MetricRegistry, RegistryMetric},
    vela::{Answer, ask},
};

/// The facts of a longer time are for the other reads.
const MAX_WINDOW_DAYS: i64 = 90;
const MAX_STATEMENTS: usize = 64;
const QUERY_ERROR: &str = "expected metric, window or from_ms/to_ms, filters, side, dim and value, cursor, limit or detail";
const SIDE_ERROR: &str = "metric has no denominator term";
const LIMIT_ERROR: &str = "limit must be between 1 and 20";
const STRATUM_ERROR: &str = "pass a declared stratum dim with one valid value";

#[derive(Debug, Clone, Copy, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Side {
    #[default]
    Numerator,
    Denominator,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Params {
    metric: String,
    window: Option<String>,
    from_ms: Option<String>,
    to_ms: Option<String>,
    side: Side,
    dim: Option<String>,
    value: Option<String>,
    cursor: Option<String>,
    limit: Option<usize>,
    detail: Detail,
    provider: Option<String>,
    model: Option<String>,
    execution_mode: Option<String>,
    session_origin: Option<String>,
    account_id: Option<String>,
    machine_id: Option<String>,
}

/// A session incarnation with matching facts. Vela sends the fields in this order.
#[derive(Debug, Serialize, Deserialize)]
struct Session {
    session_id: String,
    session_created_at_ms: i64,
    events: u64,
    first_at_ms: i64,
    last_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
struct SampleKey {
    digest: [u8; 32],
    session_id: String,
    session_created_at_ms: i64,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Cursor {
    scope: u64,
    filters: u64,
    registry_digest: String,
    complete_through_ms: i64,
    from_ms: i64,
    to_ms: i64,
    after: SampleKey,
}

struct Selection<'a> {
    metric: &'a RegistryMetric,
    term: &'a EvalMetricTerm,
    side: Side,
    stratum: Option<(String, String)>,
    filters: Filters,
    registry: &'a MetricRegistry,
    range: ResolvedTimeRange,
    limit: usize,
    detail: Detail,
    cursor: Option<Cursor>,
    filters_hash: u64,
}

impl Params {
    fn resolve(self, registry: &MetricRegistry, now: i64) -> Result<Selection<'_>, Failure> {
        let metric = registry.metric(&self.metric).ok_or("unknown eval metric")?;
        let term = select_term(metric, self.side)?;
        let stratum = resolve_stratum(registry, metric, self.dim, self.value)?;
        let limit = self.limit.unwrap_or(20);
        if !(1..=20).contains(&limit) {
            return Err(LIMIT_ERROR.into());
        }
        let filters = Filters::parse(RawFilters {
            provider: self.provider,
            model: self.model,
            execution_mode: self.execution_mode,
            session_origin: self.session_origin,
            account_id: self.account_id,
            machine_id: self.machine_id,
        })?;
        let filters_hash = filter_hash(&(
            &self.metric,
            self.side,
            &stratum,
            &filters,
            self.detail,
            limit,
        ));
        let cursor: Option<Cursor> = self
            .cursor
            .as_deref()
            .map(|raw| decode_cursor(raw, 2048))
            .transpose()?;
        let time = TimeRangeQuery {
            window: self.window.as_deref(),
            from_ms: self.from_ms.as_deref(),
            to_ms: self.to_ms.as_deref(),
        };
        let limits = TimeRangeLimits {
            min_window_ms: MIN_WINDOW_MS,
            max_window_ms: MAX_WINDOW_DAYS * EVAL_DAY_MS,
            default_window: "7d",
        };
        let range = if let Some(cursor) = &cursor {
            let Ok(pinned) = time.resolve_pinned(now, cursor.from_ms, cursor.to_ms, limits) else {
                return Err(CURSOR_ERROR.into());
            };
            pinned
        } else {
            time.resolve(now, limits)?
        };
        Ok(Selection {
            metric,
            term,
            side: self.side,
            stratum,
            filters,
            registry,
            range,
            limit,
            detail: self.detail,
            cursor,
            filters_hash,
        })
    }
}

fn select_term(metric: &RegistryMetric, side: Side) -> Result<&EvalMetricTerm, &'static str> {
    match side {
        Side::Numerator => Ok(&metric.declaration.numerator),
        Side::Denominator => metric.declaration.denominator.as_ref().ok_or(SIDE_ERROR),
    }
}

fn resolve_stratum(
    registry: &MetricRegistry,
    metric: &RegistryMetric,
    dim: Option<String>,
    value: Option<String>,
) -> Result<Option<(String, String)>, &'static str> {
    match (dim, value) {
        (None, None) => Ok(None),
        (Some(dim), Some(value)) if metric.declaration.strata.contains(&dim) => {
            let valid = match registry.strata.get(&dim) {
                Some(StratumVocabulary::Closed(values)) => values.contains(value.as_str()),
                Some(StratumVocabulary::Token(_)) => {
                    cowboy::analytical_query::valid_token(&value, 128)
                }
                None => false,
            };
            valid.then_some(Some((dim, value))).ok_or(STRATUM_ERROR)
        }
        _ => Err(STRATUM_ERROR),
    }
}

pub async fn api_evals_exemplars(
    State(state): State<Arc<AppState>>,
    authenticated: Option<Extension<AuthenticatedProductRequest>>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    let response = match Scope::authorize(&state, authenticated.map(|auth| auth.0), &headers) {
        Ok(scope) => match read(&state, &scope, &uri).await {
            Ok(bytes) => (
                [(axum::http::header::CONTENT_TYPE, "application/json")],
                bytes,
            )
                .into_response(),
            Err(error) => error.into_response(),
        },
        Err(status) => status.into_response(),
    };
    no_store(response)
}

async fn read(state: &AppState, scope: &Scope, uri: &Uri) -> Result<Vec<u8>, Failure> {
    let store = state.store.as_ref().ok_or(Failure::Unavailable)?;
    if !store.evals_mode().enabled() {
        return Err(Failure::Off);
    }
    let as_of_ms = chrono::Utc::now().timestamp_millis();
    let Ok(Query(params)) = Query::<Params>::try_from_uri(uri) else {
        return Err(QUERY_ERROR.into());
    };
    let registry = registry::snapshot(state);
    let selected = params.resolve(&registry, as_of_ms)?;
    let deadline = Instant::now() + DEADLINE;
    let horizon = Horizon::read(state, as_of_ms, deadline).await?;
    let watermark = horizon.complete_through_ms;
    selected.check_cursor(scope, watermark)?;
    let scope_key = (
        Arc::as_ptr(&state.plugin_catalog) as usize,
        scope.fingerprint(),
    );
    let key = FlightKey {
        scope: scope_key,
        query: filter_hash(&(
            "evals.exemplars",
            selected.filters_hash,
            selected.range.from_ms,
            selected.range.to_ms,
            selected.cursor.as_ref().map(|cursor| &cursor.after),
        )),
        registry_digest: registry.digest.clone(),
        complete_through_ms: watermark,
    };
    let page = match EVALS_READ.join(key) {
        Flight::Ready(page) => page,
        Flight::Follow(receiver) => follow(deadline, receiver).await?,
        Flight::Lead(leader) => {
            let result = async {
                let _permit = EVALS_READ.admit(scope_key).await?;
                let all = selected
                    .matching(reader(state)?, horizon.anchor.as_ref(), deadline)
                    .await?;
                Ok(selected.sample(state, scope, all))
            };
            leader.publish(result.await)?
        }
    };
    let resolved = ResolvedQuery {
        window: selected.range.clone(),
        aligned: false,
        filters: &selected.filters,
        detail: selected.detail,
        registry: &registry,
        packs: registry
            .packs
            .get(&selected.metric.pack)
            .into_iter()
            .collect(),
        complete_through_ms: watermark,
    };
    let mut page = (*page).clone();
    page["resolved_query"] = resolved.body(as_of_ms);
    Ok(selected.bounded_bytes(page, scope, watermark))
}

impl Selection<'_> {
    fn check_cursor(&self, scope: &Scope, watermark: i64) -> Result<(), Failure> {
        if let Some(cursor) = &self.cursor
            && (cursor.scope != scope.fingerprint()
                || cursor.registry_digest != self.registry.digest
                || cursor.complete_through_ms != watermark
                || cursor.filters != self.filters_hash)
        {
            return Err(CURSOR_ERROR.into());
        }
        Ok(())
    }

    /// All sessions with matching facts. A time with too many of them is split.
    async fn matching(
        &self,
        vela: &Reader,
        anchor: Option<&Anchor>,
        deadline: Instant,
    ) -> Result<Vec<Session>, Failure> {
        let mut all = BTreeMap::<(String, i64), Session>::new();
        let mut waiting = vec![Bounds::new(self.range.from_ms, self.range.to_ms)];
        let mut statements = 0;
        if let Some(anchor) = anchor {
            anchor.check(vela, deadline).await?;
        }
        while let Some(bounds) = waiting.pop() {
            statements += 1;
            if statements > MAX_STATEMENTS {
                return Err(Failure::VELA_TOO_MUCH);
            }
            let stratum = self.stratum.as_ref();
            let stratum = stratum.map(|(dim, value)| (dim.as_str(), value.as_str()));
            let statement =
                matching_sessions(self.metric, self.term, &self.filters, stratum, bounds)?;
            let rows = match ask(vela, &statement, deadline).await? {
                Answer::Complete(rows) => rows,
                Answer::Truncated => {
                    let middle = bounds.from_ms + (bounds.to_ms - bounds.from_ms) / 2;
                    waiting.push(Bounds::new(bounds.from_ms, middle));
                    waiting.push(Bounds::new(middle, bounds.to_ms));
                    continue;
                }
            };
            for row in rows {
                let session: Session =
                    serde_json::from_value(Value::Array(row)).map_err(|error| {
                        tracing::warn!(%error, "vela sent an unexpected session row");
                        Failure::VELA_UNAVAILABLE
                    })?;
                all.entry((session.session_id.clone(), session.session_created_at_ms))
                    .and_modify(|one| {
                        one.events += session.events;
                        one.first_at_ms = one.first_at_ms.min(session.first_at_ms);
                        one.last_at_ms = one.last_at_ms.max(session.last_at_ms);
                    })
                    .or_insert(session);
            }
        }
        Ok(all.into_values().collect())
    }

    fn sample(&self, state: &AppState, scope: &Scope, mut all: Vec<Session>) -> Value {
        if let Scope::Product(principal) = scope {
            let mut visible = HashMap::<String, Option<i64>>::new();
            all.retain(|session| {
                let id = &session.session_id;
                let created = visible.entry(id.clone()).or_insert_with(|| {
                    state.hub.session_info(id).and_then(|info| {
                        principal_can_see_session_meta(principal, &info.meta)
                            .then_some(info.meta.created_at_ms)
                            .flatten()
                    })
                });
                *created == Some(session.session_created_at_ms)
            });
        }
        json!({
            "schema": "matrix.evals.exemplars/v1",
            "sampling": {
                "population": "matching_facts",
                "scanned": all.iter().map(|session| session.events).sum::<u64>(),
            },
            "sessions": self.order(all),
        })
    }

    fn order(&self, sessions: Vec<Session>) -> Vec<(SampleKey, Session)> {
        let mut rows: Vec<_> = sessions
            .into_iter()
            .filter_map(|session| {
                let key = sample_key(&self.registry.digest, &self.metric.declaration.id, &session);
                self.cursor
                    .as_ref()
                    .is_none_or(|cursor| key > cursor.after)
                    .then_some((key, session))
            })
            .collect();
        rows.sort_unstable_by(|(left, _), (right, _)| left.cmp(right));
        rows.truncate(self.limit + 1);
        rows
    }
}

fn sample_key(registry: &str, metric: &str, session: &Session) -> SampleKey {
    let session_id = &session.session_id;
    let created = session.session_created_at_ms;
    SampleKey {
        digest: Sha256::digest(format!("{registry}|{metric}|{session_id}|{created}")).into(),
        session_id: session_id.clone(),
        session_created_at_ms: created,
    }
}

impl Selection<'_> {
    fn bounded_bytes(&self, mut page: Value, scope: &Scope, watermark: i64) -> Vec<u8> {
        let mut rows: Vec<Value> = page["sessions"]
            .take()
            .as_array_mut()
            .map(std::mem::take)
            .unwrap();
        let mut more = rows.len() > self.limit;
        rows.truncate(self.limit);
        let mut omitted = 0;
        page["resolved_query"]["metric"] = json!(self.metric.declaration.id);
        page["resolved_query"]["side"] = json!(self.side);
        if let Some((dim, value)) = &self.stratum {
            page["resolved_query"]["dim"] = json!(dim);
            page["resolved_query"]["value"] = json!(value);
        }
        loop {
            page["next_cursor"] = json!(rows.last().filter(|_| more).map(|row| {
                encode_cursor(&Cursor {
                    scope: scope.fingerprint(),
                    filters: self.filters_hash,
                    registry_digest: self.registry.digest.clone(),
                    complete_through_ms: watermark,
                    from_ms: self.range.from_ms,
                    to_ms: self.range.to_ms,
                    after: serde_json::from_value(row[0].clone()).expect("sample key"),
                })
            }));
            page["sessions"] = json!(rows.iter().map(|row| &row[1]).collect::<Vec<_>>());
            page["omitted"] = if omitted == 0 {
                json!({})
            } else {
                json!({"sessions": omitted})
            };
            let bytes = serde_json::to_vec(&page).expect("serializable exemplar page");
            if bytes.len() <= self.detail.byte_limit() {
                return bytes;
            }
            if rows.pop().is_none() {
                // Only validated declarations/filters appear in the fixed envelope.
                return serde_json::to_vec(&json!({"error": "evals_response_too_large"})).unwrap();
            }
            omitted += 1;
            more = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::evals::registry::PackGeneration;

    fn registry() -> MetricRegistry {
        let pack =
            serde_json::from_str(include_str!("../../../../../plugins/evals-tools/pack.json"))
                .unwrap();
        MetricRegistry::build([(
            PackGeneration {
                id: "evals-tools".into(),
                version: "fixture".into(),
                generation_digest: "fixture".into(),
            },
            &pack,
        )])
    }

    #[test]
    fn evals_exemplars_reject_denominator_for_quantiles() {
        let registry = registry();
        let metric = registry.metric("evals-tools/tool_latency_p95").unwrap();
        assert_eq!(select_term(metric, Side::Denominator), Err(SIDE_ERROR));
    }

    #[test]
    fn evals_exemplars_use_a_deterministic_session_incarnation_order() {
        let registry = registry();
        let metric = "evals-tools/tool_latency_p95";
        let session = |id: &str, created| Session {
            session_id: id.into(),
            session_created_at_ms: created,
            events: 1,
            first_at_ms: 100,
            last_at_ms: 100,
        };
        let first = sample_key(&registry.digest, metric, &session("sess", 1));
        assert_eq!(
            first,
            sample_key(&registry.digest, metric, &session("sess", 1))
        );
        assert_ne!(
            first.digest,
            sample_key(&registry.digest, metric, &session("sess", 2)).digest
        );
    }

    #[tokio::test]
    async fn evals_exemplars_product_operator_only_counts_visible_incarnations() {
        use crate::admin::AdminRole;
        use crate::server::evals::query::tests::{complete, fake_vela};
        use crate::server::{
            ProductPrincipal, capability_exposure::test_support::OWNER_ID, peer_notices,
        };

        let fixture = peer_notices::tests::fixture().await;
        let session = fixture.add("exemplar-visibility", "codex", true).await;
        let now = chrono::Utc::now().timestamp_millis();
        let created = session.created_at_ms.unwrap();
        let rows = [created, created + 1].map(|one| json!([session.id, one, 2, now - 10, now - 5]));
        let dir = tempfile::tempdir().unwrap();
        let vela = fake_vela(dir.path(), 0, &complete(&rows));
        let registry = registry();
        for (user_id, expected) in [(OWNER_ID, 1), ("other-product-owner", 0)] {
            let selected = Params {
                metric: "evals-tools/tool_latency_p95".into(),
                ..Params::default()
            }
            .resolve(&registry, now)
            .unwrap();
            let scope = Scope::Product(ProductPrincipal {
                user_id: user_id.into(),
                username: user_id.into(),
                role: AdminRole::Operator,
            });
            let all = selected
                .matching(&vela, None, Instant::now() + DEADLINE)
                .await
                .unwrap();
            assert_eq!(all.len(), 2);
            let payload = selected.sample(&fixture.state, &scope, all);
            assert_eq!(payload["sampling"]["scanned"], 2 * expected);
            assert_eq!(payload["sessions"].as_array().unwrap().len(), expected);
            if expected == 1 {
                assert_eq!(payload["sessions"][0][1]["session_id"], session.id);
                assert_eq!(payload["sessions"][0][1]["session_created_at_ms"], created);
            }
        }
    }
}
