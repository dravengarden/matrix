//! Owner-configured priorities, strictly inside the existing reviewer pool,
//! routine strength ceiling, provider/runtime policy and model gates.
use super::*;
use crate::managed_calls::{Purpose, Request};
use crate::server::agent_tools::ReviewPreferences;
use crate::store::preferences::skills::{Candidate, ReviewSkillConfig};

#[derive(Clone, Copy)]
pub(in crate::server::managed_calls) struct Tier {
    pub purpose: Purpose,
    pub high: bool,
}

impl Tier {
    pub fn of(request: &Request) -> Self {
        Self {
            purpose: request.purpose,
            high: request
                .labels
                .get(crate::managed_calls::review::RISK)
                .is_some_and(|risk| risk == "high"),
        }
    }

    fn rows<'a>(
        self,
        provider: &str,
        config: &'a ReviewSkillConfig,
        quota: Option<(&Value, i64)>,
    ) -> &'a [Candidate] {
        if self.purpose == Purpose::Analysis {
            return &config.tiers.analysis;
        }
        if !self.high
            && routing::fresh_remaining_percent(provider, quota).is_some_and(|remaining| {
                remaining < f64::from(config.quota_conserve_threshold_percent)
            })
        {
            return &config.quota_conserve_tiers.routine;
        }
        if self.purpose == Purpose::DesignReview {
            &config.tiers.design
        } else if self.high {
            &config.tiers.high
        } else {
            &config.tiers.routine
        }
    }
}

/// An actual signed preset and its rank in the configured priority order.
/// A table fallback sorts behind every configured match, in Tools order.
pub(in crate::server::managed_calls) const FALLBACK_PRIORITY: usize = usize::MAX - 1;

#[derive(Clone, Debug)]
pub(in crate::server::managed_calls) struct Automatic {
    pub priority: usize,
    pub preset: Value,
}

pub(in crate::server) fn preset_matches(c: &Candidate, provider: &str, preset: &Value) -> bool {
    routing::model(preset)
        .and_then(routing::analysis_family)
        .is_some_and(|family| c.matches(provider, family, routing::effort(preset)))
}

/// Never auto-select an explicit-only preference, nor the independently gated
/// Fable models and Astra efforts above high, even if the preference is empty.
fn auto_allowed(config: &ReviewSkillConfig, provider: &str, preset: &Value) -> bool {
    let Some(model) = routing::model(preset) else {
        return false;
    };
    if !managed_call_model_allowed(provider, Some(model)) {
        return false;
    }
    let family = routing::analysis_family(model);
    if family == Some("fable")
        || (model == "gpt-6.3-astra" && routing::effort(preset) != "medium")
        || crate::server::codex_models::restricted_effort(model, routing::effort(preset))
    {
        return false;
    }
    !config
        .explicit_only
        .iter()
        .any(|row| preset_matches(row, provider, preset))
}

fn pick_rows(rows: &[Candidate], provider: &str, pool: &[Value]) -> Option<Automatic> {
    rows.iter().enumerate().find_map(|(priority, row)| {
        pool.iter()
            .find(|preset| preset_matches(row, provider, preset))
            .map(|preset| Automatic {
                priority,
                preset: preset.clone(),
            })
    })
}

fn allowed_reviewers(
    runnable: &Value,
    provider: &str,
    preference: &ReviewPreferences,
    high: bool,
    caller: (bool, Option<Option<&str>>),
) -> Vec<Value> {
    let mut pool = reviewers(
        &reviewable(runnable, provider, caller.0, caller.1),
        provider,
        preference,
    );
    if !high {
        pool.retain(|preset| {
            routing::TABLE.as_ref().is_some_and(|table| {
                routing::within_routine_ceiling(
                    table,
                    provider,
                    preset,
                    runnable.as_array().map_or(&[][..], Vec::as_slice),
                )
            })
        });
    }
    pool
}

#[allow(clippy::too_many_arguments)] // Admission/discovery share this exact selection input.
pub(in crate::server::managed_calls) fn review_order(
    runnable: &Value,
    provider: &str,
    preference: &ReviewPreferences,
    config: &ReviewSkillConfig,
    tier: Tier,
    caller: (bool, Option<Option<&str>>),
    quota: Option<(&Value, i64)>,
) -> (routing::Ranked, Option<usize>) {
    let mut allowed = allowed_reviewers(runnable, provider, preference, tier.high, caller);
    let pool: Vec<_> = allowed
        .iter()
        .filter(|preset| auto_allowed(config, provider, preset))
        .cloned()
        .collect();
    let rows = tier.rows(provider, config, quota);
    let automatic = pick_rows(rows, provider, &pool).or_else(|| {
        // The existing table fallback only sees strength-bounded, runnable,
        // nonexcluded presets; its explicit-only choices cannot become auto.
        let fallback = ranked(
            &json!(pool),
            runnable,
            provider,
            preference,
            tier.high,
            quota.map(|(q, _)| q),
            quota.map_or(0, |(_, now)| now),
        );
        fallback
            .automatic
            .then(|| fallback.list.first().cloned())
            .flatten()
            .map(|preset| Automatic {
                priority: FALLBACK_PRIORITY,
                preset,
            })
    });
    let priority = automatic.as_ref().map(|a| a.priority);
    if let Some(choice) = automatic {
        allowed.retain(|preset| preset["id"] != choice.preset["id"]);
        allowed.insert(0, choice.preset);
    }
    (
        routing::Ranked {
            automatic: priority.is_some(),
            list: allowed,
        },
        priority,
    )
}

/// Analysis auto excludes requested families only as a preference; analysis
/// may still keep a Tools pin/custom options or the provider's native default.
pub(in crate::server::managed_calls) fn analysis_choice(
    runnable: &Value,
    provider: &str,
    config: &ReviewSkillConfig,
    caller: (bool, Option<Option<&str>>),
    context_ask: bool,
) -> Option<Automatic> {
    let allowed: Vec<_> = runnable
        .as_array()?
        .iter()
        .filter(|preset| auto_allowed(config, provider, preset))
        .collect();
    let other_family: Vec<_> = allowed
        .iter()
        .filter(|preset| {
            let family = routing::model(preset).and_then(routing::analysis_family);
            !config.avoid_same_family || !same_model(caller.0, caller.1, family)
        })
        .map(|preset| (*preset).clone())
        .collect();
    // Avoiding the caller's family is a preference: a Provider that offers
    // only that family (Codex: GPT-6.3-Astra) still gets its routed preset
    // rather than its unrouted native default.
    let pool = if other_family.is_empty() {
        allowed.into_iter().cloned().collect()
    } else {
        other_family
    };
    pick_rows(&config.tiers.analysis, provider, &pool).or_else(|| {
        routing::TABLE
            .as_ref()
            .and_then(|table| routing::analysis_choice(table, provider, &json!(pool), context_ask))
            .map(|preset| Automatic {
                priority: FALLBACK_PRIORITY,
                preset,
            })
    })
}

pub(in crate::server::managed_calls) fn analysis_caller_family(
    configuration: Option<&Value>,
) -> Option<Option<&'static str>> {
    configuration?
        .as_array()?
        .iter()
        .find(|option| option["id"] == "model")?
        .get("currentValue")?
        .as_str()
        .filter(|model| !model.is_empty() && *model != "default")
        .map(routing::analysis_family)
}

/// Config only lowers the per-task/child-in-turn high-risk count. The
/// existing check (including lifetime child cap and mandatory clean-stop)
/// always runs first and remains authoritative.
pub(super) fn check_rounds(
    purpose: Purpose,
    high: bool,
    has_task: bool,
    continuing: bool,
    counts: ReviewRoundCounts,
    config: Option<&ReviewSkillConfig>,
) -> Result<(), String> {
    rounds::check_rounds(purpose, high, has_task, continuing, counts)?;
    let max = high_max(config);
    if high
        && ((has_task && counts.task_in_turn >= max) || (continuing && counts.child_in_turn >= max))
    {
        return Err(format!(
            "the configured high-risk review limit is {max} rounds per task/child in this turn; stop and verify or rethink unresolved blocking findings"
        ));
    }
    Ok(())
}

pub(super) fn high_max(config: Option<&ReviewSkillConfig>) -> u64 {
    config.map_or(rounds::MAX_HIGH_REVIEW_ROUNDS, |config| {
        u64::from(config.rounds.high_max).clamp(1, rounds::MAX_HIGH_REVIEW_ROUNDS)
    })
}

pub(in crate::server::managed_calls) fn review_view(
    runnable: &Value,
    provider: &str,
    preference: &ReviewPreferences,
    config: &ReviewSkillConfig,
    caller: (bool, Option<Option<&str>>),
    quota: Option<(&Value, i64)>,
) -> Value {
    let route = |purpose, high| {
        let (ranked, priority) = review_order(
            runnable,
            provider,
            preference,
            config,
            Tier { purpose, high },
            caller,
            quota,
        );
        let entry = |preset: &Value| {
            json!({"preset":preset["id"],
            "cost":routing::TABLE.as_ref().map_or(json!("unknown"), |table| routing::cost(table,preset))})
        };
        let mut chosen = ranked
            .automatic
            .then(|| ranked.list.first().map(entry))
            .flatten();
        if let Some(value) = &mut chosen {
            // A sentinel is JSON safe and sorts behind every configured row.
            value["priority"] =
                json!(priority.map(|rank| if rank == FALLBACK_PRIORITY { 6 } else { rank }));
        }
        let explicit = ranked.list.iter().map(entry).collect::<Vec<_>>();
        (chosen, explicit)
    };
    let (routine, mut explicit) = route(Purpose::Review, false);
    if routine.is_some() {
        explicit.remove(0);
    }
    let remaining = routing::fresh_remaining_percent(provider, quota);
    json!({
        "evidence":routing::TABLE.as_ref().map(|table| &table.evidence),
        "routine":routine,
        "high":route(Purpose::Review,true).0,
        "design":route(Purpose::DesignReview,false).0,
        "design_high":route(Purpose::DesignReview,true).0,
        "cheaper":explicit,
        "quota_mode": if remaining.is_some_and(|r| r < f64::from(config.quota_conserve_threshold_percent)) {"conserve"} else {"normal"},
    })
}

pub(in crate::server::managed_calls) fn analysis_view(
    runnable: &Value,
    provider: &str,
    config: &ReviewSkillConfig,
    caller: (bool, Option<Option<&str>>),
) -> Value {
    let entry = |context_ask| {
        analysis_choice(runnable,provider,config,caller,context_ask)
        .map(|choice| json!({"preset":choice.preset["id"],"priority":if choice.priority==FALLBACK_PRIORITY {6}else{choice.priority},
            "cost":routing::TABLE.as_ref().map_or(json!("unknown"),|table| routing::cost(table,&choice.preset))}))
    };
    json!({"evidence":routing::TABLE.as_ref().map(|table| &table.evidence),"automatic":entry(false),"context_ask":entry(true)})
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::managed_calls::review::{RISK, TASK};

    fn candidate(provider: &str, family: &str, effort: &str) -> Candidate {
        Candidate {
            provider: provider.into(),
            family: family.into(),
            effort: effort.into(),
        }
    }

    fn review_request(purpose: Purpose, high: bool, reason: Option<&str>) -> Request {
        let mut labels = json!({(RISK):if high {"high"} else {"routine"},(TASK):"task"});
        if let Some(reason) = reason {
            labels["selection_reason"] = json!(reason);
        }
        serde_json::from_value(json!({
            "schema":1,"request_id":"skills-review","purpose":purpose,"instruction":"review",
            "context":{"scope":"current-worktree"},"access":"read-only","conversation":{"mode":"fresh"},
            "labels":labels
        })).unwrap()
    }

    fn codex_presets() -> Value {
        json!([
            {"id":"astra-6-3-max","values":{"model":"gpt-6.3-astra","reasoning_effort":"max"}},
            {"id":"astra-6-3-high","values":{"model":"gpt-6.3-astra","reasoning_effort":"high"}},
            {"id":"astra-6-3-medium","values":{"model":"gpt-6.3-astra","reasoning_effort":"medium"}},
            {"id":"astra-6-3-low","values":{"model":"gpt-6.3-astra","reasoning_effort":"low"}}
        ])
    }

    #[test]
    fn skills_priority_quota_substitution_and_capability_view_agree() {
        let runnable = codex_presets();
        let pref = ReviewPreferences::default();
        let mut config = ReviewSkillConfig::default();
        config.tiers.routine = vec![
            candidate("claude-code", "opus", "high"),
            candidate("codex", "astra", "medium"),
        ];
        // Older saved preferences must not lower or raise the automatic effort.
        config.quota_conserve_tiers.routine = vec![candidate("codex", "astra", "low")];
        config.tiers.high = vec![candidate("codex", "astra", "high")];
        config.tiers.design = config.tiers.high.clone();
        let call = review_request(Purpose::Review, false, None);
        let view = |quota| {
            review_view(
                &runnable,
                "codex",
                &pref,
                &config,
                (false, Some(None)),
                quota,
            )
        };
        let select = |quota| {
            admit_with_config(
                &call,
                &runnable,
                "codex",
                &pref,
                None,
                (false, Some(None)),
                quota,
                super::super::ReviewAdmission {
                    config: Some(&config),
                    ..Default::default()
                },
            )
            .unwrap()
        };
        let now = 1_800_000_000_000_i64;
        let thin = json!({"status":"available","stale":false,"limits":{"rateLimits":{"primary":{"usedPercent":90,"resetsAt":now/1000+60}}}});
        let mut stale = thin.clone();
        stale["stale"] = json!(true);
        let mut reset = thin.clone();
        reset["limits"]["rateLimits"]["primary"]["resetsAt"] = json!(now / 1000 - 1);
        for (quota, mode) in [
            (None, "normal"),
            (Some((&thin, now)), "normal"),
            (Some((&stale, now)), "normal"),
            (Some((&reset, now)), "normal"),
        ] {
            assert_eq!(select(quota), "astra-6-3-medium");
            assert_eq!(view(quota)["quota_mode"], mode);
            assert_eq!(view(quota)["routine"]["preset"], "astra-6-3-medium");
        }
        for tier in ["high", "design_high", "design"] {
            assert_eq!(view(None)[tier]["preset"], "astra-6-3-medium");
        }
        let claude = json!([
            {"id":"opus-high","values":{"model":"opus","effort":"high"}},
            {"id":"opus-max","values":{"model":"opus","effort":"max"}}
        ]);
        assert_eq!(view(None)["routine"]["priority"], 1);
        assert_eq!(
            review_view(
                &claude,
                "claude-code",
                &pref,
                &config,
                (false, Some(None)),
                None
            )["routine"]["priority"],
            0
        );
        // One-family Providers still have an automatic default.
        config.avoid_same_family = false;
        let (order, _) = review_order(
            &runnable,
            "codex",
            &pref,
            &config,
            Tier::of(&call),
            (true, Some(Some("astra"))),
            None,
        );
        assert_eq!(order.list[0]["id"], "astra-6-3-medium");
    }

    #[test]
    fn skills_design_routine_cannot_escalate_or_use_unbounded_generation_fallback() {
        let pref = ReviewPreferences::default();
        let mut config = ReviewSkillConfig::default();
        config.explicit_only.clear(); // hard exclusions remain independent.
        config.tiers.design = vec![
            candidate("claude-code", "opus", "max"),
            candidate("codex", "astra", "max"),
        ];
        let routine = review_request(Purpose::DesignReview, false, None);
        let high = review_request(
            Purpose::DesignReview,
            true,
            Some("durable state transition"),
        );
        let no_reason = review_request(Purpose::DesignReview, true, None);
        let claude = json!([
            {"id":"opus-max","values":{"model":"opus","effort":"max"}},
            {"id":"opus-high","values":{"model":"opus","effort":"high"}}
        ]);
        let select = |request: &Request, presets: &Value, provider: &str, explicit| {
            admit_with_config(
                request,
                presets,
                provider,
                &pref,
                explicit,
                (false, Some(None)),
                None,
                super::super::ReviewAdmission {
                    config: Some(&config),
                    ..Default::default()
                },
            )
        };
        assert_eq!(
            select(&routine, &claude, "claude-code", None).unwrap(),
            "opus-high"
        );
        assert_eq!(
            select(&high, &claude, "claude-code", None).unwrap(),
            "opus-max"
        );
        assert_eq!(
            select(&routine, &claude, "claude-code", Some("opus-max")).unwrap(),
            "opus-max"
        );
        assert_eq!(
            select(&no_reason, &claude, "claude-code", None).unwrap_err()["error"]["code"],
            "risk_reason_required"
        );
        let older = json!([
            {"id":"astra-max","values":{"model":"gpt-6-astra","reasoning_effort":"max"}},
            {"id":"sol-max","values":{"model":"gpt-6.1-sol","reasoning_effort":"max"}}
        ]);
        // An older signed generation still requires explicit selection.
        assert_eq!(
            select(&routine, &older, "codex", None).unwrap_err()["error"]["code"],
            "preset_unavailable"
        );
        assert_eq!(
            select(&routine, &older, "codex", Some("astra-max")).unwrap(),
            "astra-max"
        );
    }

    #[test]
    fn skills_explicit_only_is_auto_exclusion_not_a_new_explicit_gate() {
        let presets = codex_presets();
        let pref = ReviewPreferences::default();
        let mut config = ReviewSkillConfig::default();
        config.tiers.routine.clear();
        config
            .explicit_only
            .push(candidate("codex", "astra", "medium"));
        let request = review_request(Purpose::Review, false, None);
        let select = |explicit, pref: &ReviewPreferences| {
            admit_with_config(
                &request,
                &presets,
                "codex",
                pref,
                explicit,
                (false, Some(None)),
                None,
                super::super::ReviewAdmission {
                    config: Some(&config),
                    ..Default::default()
                },
            )
        };
        assert_eq!(
            select(None, &pref).unwrap_err()["error"]["code"],
            "preset_unavailable"
        );
        assert_eq!(
            select(Some("astra-6-3-medium"), &pref).unwrap(),
            "astra-6-3-medium"
        );
        // A stored `sol` reviewer list does not change the exclusion.
        let stored = ReviewPreferences {
            gpt: vec!["sol".into()],
            ..Default::default()
        };
        assert_eq!(
            select(None, &stored).unwrap_err()["error"]["code"],
            "preset_unavailable"
        );
    }

    #[test]
    fn skills_analysis_priorities_respect_family_preference_and_exclusions() {
        let mut presets = codex_presets();
        let mut config = ReviewSkillConfig::default();
        assert!(
            !config.avoid_same_family,
            "avoiding it is the owner's choice"
        );
        config.avoid_same_family = true;
        let caller = (true, Some(Some("astra")));
        // Codex offers only the caller's family: avoiding it is a preference,
        // so the routed medium preset still wins over the native default.
        assert_eq!(
            analysis_choice(&presets, "codex", &config, caller, false)
                .unwrap()
                .preset["id"],
            "astra-6-3-medium"
        );
        presets.as_array_mut().unwrap().push(
            json!({"id":"luna-max","values":{"model":"gpt-6-luna","reasoning_effort":"max"}}),
        );
        config.tiers.analysis = vec![
            candidate("codex", "astra", "low"),
            candidate("codex", "astra", "medium"),
            candidate("codex", "luna", "max"),
        ];
        assert_eq!(
            analysis_choice(&presets, "codex", &config, caller, false)
                .unwrap()
                .preset["id"],
            "luna-max"
        );
        config.avoid_same_family = false;
        assert_eq!(
            analysis_choice(&presets, "codex", &config, caller, false)
                .unwrap()
                .preset["id"],
            "astra-6-3-medium"
        );
    }

    #[test]
    fn skills_round_limit_only_lowers_existing_task_limits() {
        let mut config = ReviewSkillConfig::default();
        config.rounds.high_max = 1;
        let counts = ReviewRoundCounts {
            task_in_turn: 1,
            child_in_turn: 1,
            child_total: 1,
            total_in_turn: 1,
            ..Default::default()
        };
        assert_eq!(round_budgets(Some(&config))["high_per_task"], 1);
        assert!(check_rounds(Purpose::Review, true, true, false, counts, Some(&config)).is_err());
        assert!(
            check_rounds(
                Purpose::DesignReview,
                true,
                false,
                true,
                counts,
                Some(&config)
            )
            .is_err()
        );
        // Across owner turns the hard lifetime cap is still three, not the
        // configurable in-turn limit.
        let later = ReviewRoundCounts {
            child_total: 1,
            ..Default::default()
        };
        assert!(check_rounds(Purpose::Review, true, true, true, later, Some(&config)).is_ok());
        config.rounds.high_max = u8::MAX;
        assert_eq!(round_budgets(Some(&config))["high_per_task"], 3);
        let clean = ReviewRoundCounts {
            last_structured_clean: true,
            ..counts
        };
        assert!(check_rounds(Purpose::Review, true, true, false, clean, Some(&config)).is_err());
    }

    #[test]
    fn calls_vector_preferences() {
        use crate::server::agent_tools::ReviewEffort;
        let preference = ReviewPreferences {
            gpt_effort: ReviewEffort::Standard,
            ..Default::default()
        };
        let presets = codex_presets();
        let rows = presets.as_array().unwrap();
        let config = ReviewSkillConfig::default();
        for (purpose, high) in [
            (Purpose::Review, false),
            (Purpose::Review, true),
            (Purpose::DesignReview, true),
        ] {
            let selected = Tier { purpose, high }.rows("codex", &config, None);
            let strategy = [
                ("routine", &config.tiers.routine),
                ("high", &config.tiers.high),
                ("design", &config.tiers.design),
            ]
            .into_iter()
            .find(|(_, v)| std::ptr::eq(v.as_slice(), selected))
            .unwrap()
            .0;
            let order: Vec<_> = legacy(&presets, "codex", &preference, high)
                .iter()
                .map(|p| rows.iter().position(|item| item == p).unwrap())
                .collect();
            let pool: Vec<_> = rows
                .iter()
                .map(|p| {
                    json!({"preset":p["id"],
                "effort":routing::effort(p),"family":family(routing::model(p).unwrap()).unwrap()})
                })
                .collect();
            let fact = json!({"tag":"preferences","purpose":purpose,"high":high,"standard":true,
                "conserve":false,"families":reviewer_families("codex",&preference),"pool":pool});
            println!(
                "CALLS_VECTOR {}",
                json!([strategy,fact,{"tag":"preferences","strategy":strategy,"order":order}])
            );
        }
    }

    #[test]
    fn calls_vector_rounds() {
        for count in [0, 1, 2] {
            let counts = ReviewRoundCounts {
                total_in_turn: count,
                task_in_turn: count,
                routine_in_turn: count,
                ..Default::default()
            };
            let hint = check_rounds(Purpose::Review, false, true, false, counts, None).err();
            let reviews = vec![
                json!({"purpose":"review","task":"work","child":"example",
                "high":false,"completed":false,"reused":false});
                count as usize
            ];
            let fact = json!({"tag":"rounds","purpose":"review","task":"work","child_total":0,
                "high":false,"high_max":high_max(None),"reviews":reviews});
            let answer = json!({"tag":"rounds","hint":hint,"child_total":counts.child_total,
                "child_in_turn":counts.child_in_turn,"task_in_turn":counts.task_in_turn,
                "routine_in_turn":counts.routine_in_turn,"total_in_turn":counts.total_in_turn,
                "last_structured_clean":counts.last_structured_clean,"logged":rounds::logged_rounds(true,false,counts),
                "budgets":round_budgets(None)});
            println!(
                "CALLS_VECTOR {}",
                json!([format!("routine-{count}"), fact, answer])
            );
        }
    }

    // Encode price objects as opaque strings at the view boundary.
    fn vector_cost(value: &Value) -> String {
        value
            .as_str()
            .map_or_else(|| value.to_string(), str::to_owned)
    }

    fn vector_tier(presets: &[Value], pick: Option<Automatic>) -> Value {
        let pool:Vec<_>=presets.iter().map(|p|{
            let cost=routing::TABLE.as_ref().map_or(json!("unknown"), |t|routing::cost(t,p));
            json!({"preset":p["id"],"family":routing::analysis_family(routing::model(p).unwrap()).unwrap(),
                "effort":routing::effort(p),"cost":vector_cost(&cost)})
        }).collect();
        let mut fact = json!({"pool":pool});
        if let Some(pick) = pick {
            fact["choice"] = pick.preset["id"].clone();
            if pick.priority != FALLBACK_PRIORITY {
                fact["priority"] = json!(pick.priority);
            }
        }
        fact
    }

    #[test]
    fn calls_vector_routing() {
        let pref = ReviewPreferences::default();
        let config = ReviewSkillConfig::default();
        let caller = (false, Some(None));
        for (id, presets) in [("empty", json!([])), ("scoped", codex_presets())] {
            let tier = |purpose, high| {
                let (ranked, priority) = review_order(
                    &presets,
                    "codex",
                    &pref,
                    &config,
                    Tier { purpose, high },
                    caller,
                    None,
                );
                let pick = priority.map(|priority| Automatic {
                    preset: ranked.list[0].clone(),
                    priority,
                });
                vector_tier(&ranked.list, pick)
            };
            let analysis = |context| {
                vector_tier(
                    presets.as_array().unwrap(),
                    analysis_choice(&presets, "codex", &config, caller, context),
                )
            };
            let mut fact = json!({"tag":"routing","families":reviewer_families("codex",&pref),
                "conserve":false,"standard":false,"routine":tier(Purpose::Review,false),
                "high":tier(Purpose::Review,true),"design":tier(Purpose::DesignReview,false),
                "design_high":tier(Purpose::DesignReview,true),"analysis":analysis(false),"context_ask":analysis(true)});
            let mut answer = review_view(&presets, "codex", &pref, &config, caller, None);
            let analyses = analysis_view(&presets, "codex", &config, caller);
            answer["tag"] = json!("routing");
            for key in ["automatic", "context_ask"] {
                answer[key] = analyses[key].clone();
            }
            if let Some(table) = routing::TABLE.as_ref() {
                fact["evidence"] = json!(table.evidence);
            } else {
                answer.as_object_mut().unwrap().remove("evidence");
            }
            for key in [
                "routine",
                "high",
                "design",
                "design_high",
                "automatic",
                "context_ask",
            ] {
                if answer[key].is_object() {
                    answer[key]["cost"] = json!(vector_cost(&answer[key]["cost"]));
                }
            }
            for entry in answer["cheaper"].as_array_mut().unwrap() {
                entry["cost"] = json!(vector_cost(&entry["cost"]));
            }
            println!("CALLS_VECTOR {}", json!([id, fact, answer]));
        }
    }
}
