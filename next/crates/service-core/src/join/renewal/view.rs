//! How warm the cache of a session still is, and what its turns read from it.
//! Counts and times only, in the form that the pages already read.
use super::*;
use axum::{
    Extension, Json, Router,
    http::{StatusCode as Code, header},
    response::IntoResponse,
    routing::{get, post, put},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Ask {
    session: String,
    #[serde(default)]
    limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Choice {
    session: String,
    /// `null` follows the settings again.
    enabled: Option<bool>,
}

/// Turns that the totals cover.
const KEPT: usize = 1000;

struct Turn {
    began: u64,
    begun_ms: u64,
    ended: u64,
    ended_ms: u64,
    epoch: String,
    person: bool,
    frame: String,
}

fn turns(tx: &Transaction<'_>, session: &str) -> Result<Vec<Turn>> {
    let mut q = tx.prepare(
        "SELECT f.position,f.changed,e.position,e.changed,e.epoch,
           EXISTS(SELECT 1 FROM service_ops o WHERE o.attempt=b.attempt AND o.session=b.session
             AND json_type(CAST(o.principal AS TEXT),'$.Person') IS NOT NULL AND o.id NOT GLOB 'command:notice*'),
           t.frame
         FROM service_begin b
         JOIN service_frames f ON f.session=b.session AND f.epoch=b.worker AND f.seq=b.position
         JOIN service_end n ON n.attempt=b.attempt
         JOIN service_frames e ON e.session=n.session AND e.epoch=n.worker AND e.seq=n.position
         JOIN transcript_events t ON t.session=e.session AND t.epoch=e.epoch AND t.seq=e.seq
         WHERE b.session=? AND f.position>? ORDER BY f.position DESC LIMIT ?",
    )?;
    let mut all = q
        .query_map((session, clearing::position(tx, session)?, KEPT), |r| {
            Ok(Turn {
                began: r.get(0)?,
                begun_ms: r.get(1)?,
                ended: r.get(2)?,
                ended_ms: r.get(3)?,
                epoch: r.get(4)?,
                person: r.get(5)?,
                frame: r.get(6)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    all.reverse();
    Ok(all)
}

fn positions(tx: &Transaction<'_>, sql: &str, session: &str) -> Result<Vec<u64>> {
    let mut q = tx.prepare(sql)?;
    Ok(q.query_map([session], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

fn share(part: u64, whole: u64) -> Option<f64> {
    (whole > 0).then_some(part as f64 / whole as f64)
}

/// Each turn, and all of them together.
fn measure(tx: &Transaction<'_>, session: &str) -> Result<(Vec<Value>, Value)> {
    let all = turns(tx, session)?;
    let fresh = positions(
        tx,
        "SELECT position FROM service_cache_boundaries WHERE session=? ORDER BY position",
        session,
    )?;
    let compacted = positions(
        tx,
        "SELECT position FROM service_frames INDEXED BY service_frame_kind WHERE session=? AND kind='compaction' ORDER BY position",
        session,
    )?;
    let mut rows = Vec::new();
    let [mut measured, mut hits, mut renewed, mut shorter] = [0u64; 4];
    let [mut input, mut output, mut covered, mut cached, mut thought] = [0u64; 5];
    let mut last: Option<&Turn> = None;
    for turn in &all {
        let since = last.map_or(0, |t| t.ended);
        let within = |found: &[u64], to: u64| found.iter().any(|p| *p > since && *p < to);
        let (new, short) = (within(&fresh, turn.began), within(&compacted, turn.ended));
        renewed += u64::from(new);
        shorter += u64::from(short);
        let event = serde_json::from_str::<Value>(&turn.frame)
            .map(|mut v| v["frame"]["event"].take())
            .unwrap_or_default();
        let usage = &event["usage"];
        let count = |name: &str| usage[name].as_u64();
        let read = count("input_tokens");
        let hit = count("cached_input_tokens").filter(|n| read.is_some_and(|all| *n <= all));
        if let Some(n) = read {
            measured += 1;
            input = input.saturating_add(n);
            output = output.saturating_add(count("output_tokens").unwrap_or_default());
            thought = thought.saturating_add(count("reasoning_tokens").unwrap_or_default());
        }
        if let (Some(n), Some(hit)) = (read, hit) {
            hits += 1;
            covered = covered.saturating_add(n);
            cached = cached.saturating_add(hit);
        }
        let missed = read.zip(hit).map(|(n, hit)| n - hit);
        rows.push(json!({
            "turn_end_seq":turn.ended - 1,"occurred_at_ms":turn.ended_ms,"model":null,
            "stop_reason":event["stop_reason"].as_str().unwrap_or_default(),
            "prompt_origin":if turn.person {"human"} else {"agent"},
            "idle_gap_ms":last.filter(|t| t.ended_ms > 0).map(|t| turn.begun_ms.saturating_sub(t.ended_ms)),
            "new_worker":last.is_some_and(|t| t.epoch != turn.epoch),
            "renewed":new,"compacted":short,"usage_observed":read.is_some(),
            "inclusive_input_tokens":read,"cached_read_tokens":hit,"cache_write_tokens":null,
            "uncached_input_tokens":missed,"other_uncached_input_tokens":null,
            "output_tokens":count("output_tokens"),"reasoning_tokens":count("reasoning_tokens"),
            "cached_input_share":read.zip(hit).and_then(|(n, hit)| share(hit, n)),
        }));
        last = Some(turn);
    }
    let known = |n: u64, covered: u64| (covered > 0).then_some(n);
    let turns = all.len() as u64;
    Ok((
        rows,
        json!({
            "total_turns":turns,"eligible_turns":turns,"observed_usage_turns":measured,
            "observed_cache_turns":hits,"observed_cache_write_turns":0,
            "renewed_turns":renewed,"compacted_turns":shorter,
            "inclusive_input_tokens":known(input,measured),"output_tokens":known(output,measured),
            "reasoning_tokens":known(thought,measured),
            "observed_cache_input_tokens":known(covered,hits),"cached_read_tokens":known(cached,hits),
            "uncached_input_tokens":known(covered.saturating_sub(cached),hits),
            "cache_write_tokens":null,"other_uncached_input_tokens":null,
            "cached_input_share":share(cached,covered),
            "uncached_input_share":share(covered.saturating_sub(cached),covered),
        }),
    ))
}

impl Joined {
    fn cache_view(&self, session: &str, limit: usize) -> Result<Value> {
        let reg = self.registration(session)?;
        let now = (self.now)();
        let waiting = self.db.read(&key(session), None)?.is_some_and(|t| {
            serde_json::from_str::<Value>(&t.proposal.state)
                .is_ok_and(|s| s["cursor"]["queue"] != json!([]))
        });
        let busy_outside = self
            .runtime
            .lock()
            .unwrap()
            .background
            .get(session)
            .is_some_and(|(_, n)| *n > 0);
        let config = self.everyday.current();
        self.db.read_with(|tx| {
            let (policy, found) = decide(tx, session, &reg, now)?;
            let (rows, totals) = measure(tx, session)?;
            let due = found.outcome == RENEWED;
            let view = machine::view(tx, session)?;
            let active = view.as_ref().is_some_and(|v| v.turn.is_some() && !v.exited);
            let dormant = view.as_ref().is_none_or(|v| v.exited);
            let pending = waiting || (busy_outside && !dormant) || unfinished(tx, session)?;
            let start = context_start(tx, session)?;
            // Also within a turn that runs.
            let spoke: Option<u64> = tx.query_row(
                &format!(
                    "SELECT max(changed) FROM (SELECT f.changed,e.frame FROM service_frames f
                     JOIN transcript_events e USING(session,epoch,seq)
                     WHERE f.session=? AND f.position>? ORDER BY f.position DESC LIMIT 64) e WHERE {OUTPUT}"
                ),
                (session, start),
                |r| r.get(0),
            )?;
            let fork = excluded(tx, session, &reg)?;
            let restriction = match fork {
                Some("fork") => Some("A native fork keeps the conversation it was copied from."),
                Some(_) => Some("Only sessions that a person owns are renewed."),
                None => None,
            };
            let blocked = match found.outcome {
                "fork" | "ineligible" | "no_preset" | "disabled" | "background" => Some(found.outcome),
                _ => None,
            };
            let usual = rules::usual_minutes(&reg.provider);
            let threshold = policy.idle_minutes.or(usual);
            let used = found.used.unwrap_or_default();
            let cold = threshold.zip(found.idle_ms).is_some_and(|(m, idle)| idle >= m * 60_000);
            let measured = totals["observed_cache_turns"].as_u64().unwrap_or_default();
            let ratio = |name: &str| share(totals[name].as_u64().unwrap_or_default(), totals["total_turns"].as_u64().unwrap_or_default());
            let coverage = json!({
                "accounting_source":"worker","granularity":"turn","backfill_complete":true,
                "oldest_fact_ms":rows.first().map(|r| &r["occurred_at_ms"]),
                "newest_fact_ms":rows.last().map(|r| &r["occurred_at_ms"]),
                "usage_coverage_ratio":ratio("observed_usage_turns"),
                "cache_coverage_ratio":ratio("observed_cache_turns"),
            });
            let recent: Vec<_> = rows.iter().rev().take(limit).collect();
            Ok(json!({
                "metrics":{
                    "session_id":session,"provider":reg.provider,
                    "provider_account_id":reg.account().unwrap_or(&self.original),
                    "totals":totals,"by_model":[],"recent_turns":recent,"coverage":coverage,
                    "capabilities":{"telemetry_level":"turn","observed_cache_read":measured > 0,
                        "observed_cache_write":false,"supports_idle_rollover":fork.is_none() && usual.is_some(),
                        "policy_restricted":false,"supports_gateway_keepalive":false,
                        "keepalive_capability_status":"unsupported","rollover_restriction":restriction},
                    "strategy":{"effective_mode":if policy.enabled {"rollover"} else {"off"},
                        "rollover":{"availability":"available","supported":fork.is_none() && usual.is_some(),
                            "policy_restricted":false,"enabled":policy.enabled,
                            "inherited":policy.session_override.is_none(),
                            "session_override":policy.session_override,
                            "idle_minutes":policy.idle_minutes,"recommended_idle_minutes":usual,
                            "min_context_tokens":policy.min_context_tokens,"due":due && !active,
                            "restriction":restriction},
                        "gateway_keepalive":{"supported":false,"enabled":false,"handoff_supported":false}},
                    "idle_ms":found.idle_ms,
                    "model_idle_ms":spoke.filter(|t| *t > 0).map(|t| now.saturating_sub(t)),
                    "context_used":found.used,"context_stale":found.stale,
                    "active_turn":active,"pending_work":pending,"dormant":dormant,
                    "cache_impact_policy":{
                        "preserving_options":config.get(&matrix_config::schema::SESSIONS_CACHE_PRESERVING_OPTIONS),
                        "breaking_options":config.get(&matrix_config::schema::SESSIONS_CACHE_BREAKING_OPTIONS)},
                },
                "renewal":{
                    "policy":policy,"context_used":used,"context_stale":found.stale,
                    "idle_ms":found.idle_ms,"due":due && !active,"dormant":dormant,"pending_work":pending,
                    "keepalive_handoff_supported":false,"recommended_idle_minutes":usual,
                    "policy_restricted":false,"restriction":restriction,
                    "cold_resume_estimate":{"likely_cold":cold && !active && !found.stale && used >= policy.min_context_tokens,
                        "threshold_minutes":threshold,"context_tokens":used,"context_stale":found.stale},
                    "renewal_blocked_by":if active {None} else {blocked},
                },
            }))
        })
    }

    fn choose_renewal(&self, q: &Choice) -> Result<Code> {
        let reg = self.registration(&q.session)?;
        let code = self.db.write_with(|tx| {
            if q.enabled == Some(true) && excluded(tx, &q.session, &reg)?.is_some() {
                return Ok(Code::UNPROCESSABLE_ENTITY);
            }
            match q.enabled {
                Some(on) => tx.execute(
                    "INSERT OR REPLACE INTO service_cache_choices VALUES(?,?)",
                    (&q.session, on),
                )?,
                None => tx.execute(
                    "DELETE FROM service_cache_choices WHERE session=?",
                    [&q.session],
                )?,
            };
            Ok(Code::OK)
        })?;
        self.runtime.lock().unwrap().cache_look.remove(&q.session);
        self.wake_dispatch();
        Ok(code)
    }

    /// Another session, or one of another person, is not told apart.
    fn own_session(&self, caller: &Caller, session: &str) -> Result<bool> {
        let Caller::Person { subject } = caller else {
            return Ok(false);
        };
        let owner = Principal::Person(subject.clone());
        self.db.read_with(|tx| {
            Ok(owner.signed_in()
                && Self::registration_in(tx, session)?.is_some_and(|r| r.owner.managed_by(&owner))
                && manage::trashed(tx, session)?.is_none())
        })
    }

    pub(crate) fn renewal_routes(&self, on: bool) -> Router {
        if !on {
            return Router::new();
        }
        let (read, write) = (self.clone(), self.clone());
        let (get_all, put_all) = (self.db.clone(), self.db.clone());
        let sessions = Router::new()
            .route(
                "/v1/cache",
                post(
                    move |Extension(who): Extension<Caller>, Json(q): Json<Ask>| {
                        answer(move || {
                            if !read.own_session(&who, &q.session)? {
                                return Ok((Code::NOT_FOUND, Value::Null));
                            }
                            let limit = q.limit.unwrap_or(25).clamp(1, 100);
                            Ok((Code::OK, read.cache_view(&q.session, limit)?))
                        })
                    },
                ),
            )
            .route(
                "/v1/cache/choice",
                put(
                    move |Extension(who): Extension<Caller>, Json(q): Json<Choice>| {
                        answer(move || {
                            if !write.own_session(&who, &q.session)? {
                                return Ok((Code::NOT_FOUND, Value::Null));
                            }
                            let code = write.choose_renewal(&q)?;
                            Ok((code, write.cache_view(&q.session, 1)?["renewal"].take()))
                        })
                    },
                ),
            );
        sessions.route(
            "/v1/settings/cache",
            get(move |Extension(who): Extension<Caller>| {
                answer(move || {
                    let Caller::Person { subject } = who else {
                        return Ok((Code::FORBIDDEN, Value::Null));
                    };
                    get_all.read_with(|tx| settings::preferences(tx, &subject, None))
                })
            })
            .put(
                move |Extension(who): Extension<Caller>, Json(edit): Json<settings::Edit>| {
                    answer(move || {
                        let Caller::Person { subject } = who else {
                            return Ok((Code::FORBIDDEN, Value::Null));
                        };
                        put_all.write_with(|tx| settings::preferences(tx, &subject, Some(edit)))
                    })
                },
            ),
        )
    }
}

async fn answer(
    work: impl FnOnce() -> Result<(Code, Value)> + Send + 'static,
) -> axum::response::Response {
    match tokio::task::spawn_blocking(work).await {
        Ok(Ok((code, body))) => {
            (code, [(header::CACHE_CONTROL, "no-store")], Json(body)).into_response()
        }
        _ => Code::SERVICE_UNAVAILABLE.into_response(),
    }
}
