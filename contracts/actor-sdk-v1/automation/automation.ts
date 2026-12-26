/**
 * One automation: its revisions, approvals, schedule and runs. The host
 * verifies people, bindings and Machines, computes schedule slots and counts
 * runs of other automations. It then states those facts in an input; every
 * rule about this automation's own state is here.
 */
import { transition } from "../transition.ts";
import type { ActorSnapshot, Json, TransitionEnvelope } from "../types.ts";
import { Refusal, touch, ENDED, TRIAGE, type Draft } from "./draft.ts";
import type { AutomationInput, Of } from "./input.ts";
import { stage, confirm, pause, prune, unstage } from "./approval.ts";
import { takeSlot, runNow, onRun, NOTIFY } from "./runs.ts";
import type { Automation, AutomationState, BodyState, IndexState, Run } from "./state.ts";

export const DUE = "automation.due";
export const PUSH = "automation.push";
const MAX_ENDED_RUNS = 100;
const MAX_CHALLENGES = 32;
const MAX_RESULTS = 32;


/** The host said which browsers want this notification: push to each. */
function onEffect(draft: Draft, input: Of<"matrix.effect">): void {
  const { kind, outcome, result } = input.payload;
  if (kind !== NOTIFY || outcome !== "applied") return;
  if (result === null || typeof result !== "object" || !("targets" in result) ||
    !("run_id" in result) || !("category" in result) || !Array.isArray(result["targets"]))
    throw new Error("Invalid notification");
  const { targets, ...notice } = result;
  const recipients: readonly Json[] = targets;
  for (const target of recipients) {
    if (target === null || typeof target !== "object" || !("endpoint_sha256" in target)) throw new Error("Invalid target");
    draft.effects.push({
      effectId: `${notice["run_id"]}:push:${notice["category"]}:${target["endpoint_sha256"]}`,
      class: "idempotent",
      payload: { kind: PUSH, ...notice, ...target },
    });
  }
}

function apply(draft: Draft, input: AutomationInput): Json {
  const { s } = draft;
  switch (input.type) {
    case "stage":
      return stage(draft, input);
    case "prune":
      return prune(draft, input);
    case "unstage":
      return unstage(draft, input);
    case "restage_needed":
      if (s.automation.pending_revision_id !== input.revision_id) return false;
      s.automation.restage_reason = input.reason;
      touch(s.automation, input.now_ms);
      return true;
    case "challenge": {
      const now = input.challenge.created_at_ms;
      const open = s.challenges.filter((other) => other.expires_at_ms > now);
      s.challenges = [...open, input.challenge].slice(-MAX_CHALLENGES);
      return null;
    }
    case "confirm":
      return confirm(draft, input);
    case "pause":
      return pause(draft, input);
    case "slot":
      return takeSlot(draft, input);
    case "run_now":
      return runNow(draft, input);
    case "matrix.effect":
      onEffect(draft, input);
      return null;
    case "matrix.wake":
      if (s.wake_at_ms === input.atMs) {
        s.wake_at_ms = null;
        draft.effects.push({
          effectId: `${s.automation.id}:due:${input.atMs}`,
          class: "idempotent",
          payload: { kind: DUE },
        });
      }
      return null;
    case "index.add":
    case "body.put":
    case "body.drop":
    case "import":
      throw new Refusal("invalid_input");
    case "bind":
    case "claim":
    case "defer":
    case "fence_confirmed":
    case "malformed":
    case "readmit":
    case "report":
    case "seen":
    case "settle":
    case "settling":
    case "start":
    case "stop":
      return onRun(draft, input);
  }
}

/** Forget old ended runs, first those that nobody needs to look at. */
function trimRuns(s: AutomationState): void {
  let extra = s.runs.filter((run) => ENDED.includes(run.state)).length - MAX_ENDED_RUNS;
  const drop = (candidate: (run: Run) => boolean): void => {
    s.runs = s.runs.filter((run) => extra <= 0 || !candidate(run) || extra-- <= 0);
  };
  drop((run) => ENDED.includes(run.state) && (!TRIAGE.includes(run.state) || Boolean(run.seen_at_ms)));
  drop((run) => ENDED.includes(run.state));
}

/** When the host should next look at this automation. */
function nextWake({ automation, runs }: AutomationState): number | null {
  const times = runs
    .filter((run) => ["deferred_quota", "deferred_capacity"].includes(run.state))
    .map((run) => run.deferred_until_ms);
  if (automation.state === "active" && !automation.circuit_open_latched)
    times.push(automation.next_due_at_ms);
  const known = times.filter((time) => time !== null);
  return known.length > 0 ? Math.min(...known) : null;
}

type AnyState = AutomationState | IndexState | BodyState;

export function proposeAutomation(
  snapshot: ActorSnapshot<AnyState | null>,
  opId: string,
  input: AutomationInput,
  now: number,
): TransitionEnvelope<AnyState> {
  const proposal = transition<AnyState>(snapshot.actorId, snapshot.version, opId);
  const old = snapshot.state;
  if (input.type === "index.add") {
    const ids = old !== null && "ids" in old ? old.ids : [];
    return proposal.setState({ ids: [...new Set([...ids, input.id])] }).build();
  }
  if (input.type === "body.put" || input.type === "body.drop")
    return proposal.setState({ body: input.type === "body.put" ? input.body : null }).build();
  // The old rows stay authoritative for nobody once the actor exists.
  if (input.type === "import") return proposal.setState(old ?? input.state).build();
  const fresh = (automation: Automation): AutomationState => ({
    automation,
    revisions: [],
    runs: [],
    challenges: [],
    fences: [],
    receipts: [],
    results: [],
    wake_at_ms: null,
  });
  if (old !== null && !("automation" in old)) throw new Error("no such automation");
  const existing = old;
  const base = existing ?? (input.type === "stage" ? fresh(input.automation) : null);
  if (base === null) throw new Error("no such automation");
  let draft: Draft = { s: structuredClone(base), effects: [] };
  let error: string | null = null;
  let value: Json = null;
  try {
    value = apply(draft, input);
  } catch (refusal) {
    if (!(refusal instanceof Refusal)) throw refusal;
    // Nothing may remain of a first revision that was refused.
    if (existing === null) throw refusal;
    draft = { s: structuredClone(existing), effects: [] };
    error = refusal.message;
  }
  const { s, effects } = draft;
  trimRuns(s);
  if (!input.type.startsWith("matrix."))
    s.results = [...s.results, { op: opId, error, value }].slice(-MAX_RESULTS);
  const wake = nextWake(s);
  if (input.type !== "matrix.wake" && wake !== null && wake > now && wake !== s.wake_at_ms) {
    s.wake_at_ms = wake;
    proposal.scheduleWake({ atMs: wake, payload: null });
  }
  for (const effect of effects) proposal.reserveEffect(effect);
  return proposal.setState(s).build();
}
