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

fn share(part: u64, whole: u64) -> Option<f64> {
    (whole > 0).then_some(part as f64 / whole as f64)
}

fn row(t: &facts::Turn, model: Option<&str>) -> Value {
    let both = t.input.zip(t.cached);
    json!({
        "turn_end_seq":t.ended - 1,"occurred_at_ms":t.ended_ms,"model":model,
        "stop_reason":t.reason,"prompt_origin":if t.person {"human"} else {"agent"},
        "idle_gap_ms":t.gap_ms,"new_worker":t.new_worker,
        "renewed":t.renewed,"compacted":t.compacted,"usage_observed":t.input.is_some(),
        "inclusive_input_tokens":t.input,"cached_read_tokens":t.cached,"cache_write_tokens":t.written,
        "uncached_input_tokens":both.map(|(n, hit)| n - hit),
        "other_uncached_input_tokens":both.zip(t.written).map(|((n, hit), new)| n - hit - new),
        "output_tokens":t.output,"reasoning_tokens":t.thought,
        "cached_input_share":both.and_then(|(n, hit)| share(hit, n)),
    })
}

fn sums(t: &facts::Totals) -> Value {
    let known = |n: u64, turns: u64| (turns > 0).then_some(n);
    let missed = t.covered.saturating_sub(t.cached);
    json!({
        "total_turns":t.turns,"eligible_turns":t.turns,"observed_usage_turns":t.measured,
        "observed_cache_turns":t.hits,"observed_cache_write_turns":t.writes,
        "renewed_turns":t.renewed,"compacted_turns":t.compacted,
        "inclusive_input_tokens":known(t.input,t.measured),"output_tokens":known(t.output,t.measured),
        "reasoning_tokens":known(t.thought,t.measured),
        "observed_cache_input_tokens":known(t.covered,t.hits),"cached_read_tokens":known(t.cached,t.hits),
        "uncached_input_tokens":known(missed,t.hits),
        "cache_write_tokens":known(t.written,t.writes),
        // Only when the parts of every turn are known.
        "other_uncached_input_tokens":(t.hits > 0 && t.writes == t.hits).then(|| missed.saturating_sub(t.written)),
        "cached_input_share":share(t.cached,t.covered),"uncached_input_share":share(missed,t.covered),
    })
}

/// Most input first, as in the old Matrix.
fn by_model(turns: &[facts::Turn], models: &[(u64, String)]) -> Vec<Value> {
    let mut all = std::collections::BTreeMap::<&str, Vec<&facts::Turn>>::new();
    for turn in turns {
        let model = facts::model_of(models, turn).unwrap_or("unknown");
        all.entry(model).or_default().push(turn);
    }
    let mut all: Vec<_> = all
        .into_iter()
        .map(|(model, turns)| (model, facts::totals(turns)))
        .collect();
    all.sort_by_key(|(_, t)| std::cmp::Reverse(t.input));
    all.iter()
        .map(|(model, t)| json!({"model":model,"totals":sums(t)}))
        .collect()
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
        let (facts, all) = self.cache_facts(session, false)?;
        let (policy, found, turns, models, view, open, fork) = self.db.read_with(|tx| {
            let (policy, found) = decide(tx, session, &reg, &facts, now)?;
            Ok((
                policy,
                found,
                facts::recent(tx, session, facts::KEPT)?,
                facts::models(tx, session)?,
                machine::view(tx, session)?,
                unfinished(tx, session)?,
                excluded(tx, session, &reg)?,
            ))
        })?;
        let totals = facts::totals(&turns);
        let due = found.outcome == RENEWED;
        let active = view.as_ref().is_some_and(|v| v.turn.is_some() && !v.exited);
        let dormant = view.as_ref().is_none_or(|v| v.exited);
        let pending = waiting || (busy_outside && !dormant) || open;
        // Also within a turn that runs.
        let spoke = Some(facts.spoke_ms).filter(|t| *t > 0);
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
        let cold = threshold
            .zip(found.idle_ms)
            .is_some_and(|(m, idle)| idle >= m * 60_000);
        let coverage = json!({
            "accounting_source":"worker","granularity":"turn","backfill_complete":all,
            "oldest_fact_ms":totals.oldest_ms,"newest_fact_ms":turns.first().map(|t| t.ended_ms),
            "usage_coverage_ratio":share(totals.measured,totals.turns),
            "cache_coverage_ratio":share(totals.hits,totals.turns),
        });
        let recent: Vec<_> = turns
            .iter()
            .take(limit)
            .map(|t| row(t, facts::model_of(&models, t)))
            .collect();
        Ok(json!({
            "metrics":{
                "session_id":session,"provider":reg.provider,
                "provider_account_id":reg.account().unwrap_or(&self.original),
                "totals":sums(&totals),"by_model":by_model(&turns, &models),"recent_turns":recent,"coverage":coverage,
                "capabilities":{"telemetry_level":"turn","observed_cache_read":totals.hits > 0,
                    "observed_cache_write":totals.writes > 0,"supports_idle_rollover":fork.is_none() && usual.is_some(),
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
                "model_idle_ms":spoke.map(|t| now.saturating_sub(t)),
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
        let choose = move |Extension(who): Extension<Caller>, Json(q): Json<Choice>| {
            answer(move || {
                if !write.own_session(&who, &q.session)? {
                    return Ok((Code::NOT_FOUND, Value::Null));
                }
                let code = write.choose_renewal(&q)?;
                Ok((code, write.cache_view(&q.session, 1)?["renewal"].take()))
            })
        };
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
                // A session asks for it in the name of its owner with a POST.
                put(choose.clone()).post(choose),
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
    match tasks::blocking(work).await {
        Ok(Ok((code, body))) => {
            (code, [(header::CACHE_CONTROL, "no-store")], Json(body)).into_response()
        }
        _ => Code::SERVICE_UNAVAILABLE.into_response(),
    }
}
