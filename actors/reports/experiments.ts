import {
  decodeAnswer,
  Refusal,
  type T_Answer,
  type T_Experiment,
  type T_Assignments,
  type T_Cohort,
  type T_Arm,
  type T_Index,
} from "./contract.generated.ts";

export function index(f: T_Index): T_Answer | Refusal {
  const counts = new Map<string, number>();
  for (const id of f.pending_experiment_ids) counts.set(id, (counts.get(id) ?? 0) + 1);
  return decodeAnswer({
    tag: f.tag,
    pending_proposals_total: f.pending_experiment_ids.length,
    experiments: f.page.map(({ experiment_id, assignments }) => {
      const randomized = assignments.filter((a) => a.randomized);
      return {
        experiment_id,
        pending_proposals: counts.get(experiment_id) ?? 0,
        randomized_assigned: randomized.length,
        randomized_exposed: randomized.filter((a) => a.exposure_state === "exposed").length,
      };
    }),
  });
}

function rate(n: number, d: number) {
  return d === 0 ? 0 : n / d;
}

function summarize(arm: T_Arm, rows: T_Assignments) {
  let calls = 0,
    errors = 0,
    help = 0,
    repeated = 0,
    results = 0,
    pages = 0,
    complete = 0,
    tokens = 0,
    turns = 0,
    zero = 0;
  const durations = rows.flatMap(({ calls: c, turns: t }) => {
    calls += c?.total_calls ?? 0;
    if ((c?.total_calls ?? 0) === 0) zero++;
    errors += c?.error_calls ?? 0;
    help += c?.help_calls ?? 0;
    repeated += c?.repeat_help_calls ?? 0;
    results += c?.calls_result_calls ?? 0;
    pages += c?.paginated_calls ?? 0;
    if (t !== undefined && t.usage_observed_turns > 0) {
      complete++;
      turns += t.usage_observed_turns;
      tokens += t.total_tokens;
    }
    return c?.durations_ms ?? [];
  });
  durations.sort((a, b) => a - b);
  return {
    role: arm.role,
    weight_bps: arm.weight_bps,
    assigned_total: rows.length,
    exposed: rows.filter((a) => a.exposure_state === "exposed").length,
    assigned_unexposed: rows.filter((a) => a.exposure_state === "assigned_unexposed").length,
    zero_calls: zero,
    usage_telemetry_complete: complete,
    total_calls: calls,
    error_rate: rate(errors, calls),
    repeat_help_rate: rate(repeated, help),
    calls_result_pagination_rate: rate(pages, results),
    tokens_per_turn: rate(tokens, turns),
    p95_latency_ms: durations[Math.ceil((durations.length - 1) * 0.95)] ?? 0,
  };
}

function cohortCounts(rows: T_Assignments, control: T_Arm, treatment: T_Arm) {
  const cohorts = new Map<number, Readonly<Record<keyof T_Cohort, number>>>();
  for (const a of rows) {
    const revision = a.experiment_revision;
    const c = cohorts.get(revision) ?? {
      revision,
      observed_control: 0,
      observed_treatment: 0,
      weight_control_bps: control.weight_bps,
      weight_treatment_bps: treatment.weight_bps,
    };
    if (a.arm_id === control.id)
      cohorts.set(revision, {
        ...c,
        observed_control: c.observed_control + 1,
        weight_control_bps: a.assignment_prob_bps ?? c.weight_control_bps,
      });
    else if (a.arm_id === treatment.id)
      cohorts.set(revision, {
        ...c,
        observed_treatment: c.observed_treatment + 1,
        weight_treatment_bps: a.assignment_prob_bps ?? c.weight_treatment_bps,
      });
    else cohorts.set(revision, c);
  }
  return [...cohorts.values()].sort((a, b) => a.revision - b.revision);
}

function cell(rows: T_Assignments, id: string) {
  const selected = rows.filter((a) => a.arm_id === id);
  const exposed = selected.filter((a) => a.exposure_state === "exposed").length;
  const covered = selected.filter(
    (a) => a.exposure_state === "exposed" || (a.turns?.usage_observed_turns ?? 0) > 0,
  ).length;
  return { assigned: selected.length, exposed, coverage: rate(covered, selected.length) };
}

export function experiment(f: T_Experiment): T_Answer | Refusal {
  const control = f.arms.find((a) => a.role === "control");
  const treatment = f.arms.find((a) => a.id === f.primary_treatment && a.role === "treatment");
  if (
    control === undefined ||
    treatment === undefined ||
    new Set(f.arms.map((a) => a.id)).size !== f.arms.length
  )
    return new Refusal();
  const rows = f.assignments.filter(
    (a) =>
      a.randomized &&
      a.arm_id !== null &&
      (f.provider_filter === null || (a.provider ?? "") === f.provider_filter),
  );
  const arms = Object.fromEntries(
    f.arms.map((a) => [
      a.id,
      summarize(
        a,
        rows.filter((row) => row.arm_id === a.id),
      ),
    ]),
  );
  let complete = 0,
    assigned = 0;
  for (const a of Object.values(arms)) {
    assigned += a.assigned_total;
    // An entire arm without usage telemetry falls back to exposure.
    complete += a.usage_telemetry_complete === 0 ? a.exposed : a.usage_telemetry_complete;
  }
  const cells = f.planned_cells.map(({ provider, model }) => {
    const matches = rows.filter(
      (a) =>
        (provider === "*" || provider === (a.provider ?? "other")) &&
        (model === "*" || model === (a.turns?.observed_model ?? a.calls?.observed_model ?? "*")),
    );
    const c = cell(matches, control.id),
      t = cell(matches, treatment.id);
    return {
      provider,
      model,
      assigned_control: c.assigned,
      assigned_treatment: t.assigned,
      exposed_control: c.exposed,
      exposed_treatment: t.exposed,
      coverage_control: c.coverage,
      coverage_treatment: t.coverage,
      facts_loss_detected: f.facts_loss_detected,
    };
  });
  return decodeAnswer({
    tag: f.tag,
    experiment_id: f.experiment_id,
    revision: f.revision,
    state: f.state,
    mode: f.provider_filter === null ? f.mode : "exploratory",
    cutoff_ms: f.cutoff_ms,
    elapsed_days: Math.max(0, f.cutoff_ms - (f.started_at_ms ?? f.cutoff_ms)) / 86400000,
    safety_fenced: f.safety_fenced,
    confirmed_safety_breaches: f.confirmed_safety_breaches,
    facts_loss_detected: f.facts_loss_detected,
    telemetry_coverage: rate(complete, assigned),
    arms,
    cells,
    cohort_counts: cohortCounts(rows, control, treatment),
    subagent_summary: { total_calls: f.subagent_calls, error_calls: f.subagent_errors },
  });
}
