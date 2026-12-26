import { expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { buildAutomationPack, packPath } from "../../../tools/build-automation-pack.ts";
import type { EffectIntent, Json } from "../types.ts";
import { proposeAutomation } from "./automation.ts";
import type { AutomationInput } from "./input.ts";
import type { Automation, AutomationState, Challenge, Revision, RunPhase } from "./state.ts";

const free = { other_runs: 0, other_account_runs: 0, max_runs: 4, max_account_runs: 1 };
const place = { execution_machine_id: "m1", runtime_machine_id: "m1" };
const slot = (at: number) => ({ slot: at, due: at + 5 });

const automation: Automation = {
  id: "auto-1",
  owner_user_id: "u1",
  slug: "daily",
  title: "Daily",
  description: "",
  state: "pending_approval",
  circuit_open_latched: false,
  active_revision_id: null,
  pending_revision_id: null,
  restage_reason: null,
  last_run_id: null,
  pause_epoch: 0,
  schedule_anchor_ms: null,
  last_scheduled_slot_ms: null,
  next_slot_at_ms: null,
  next_due_at_ms: null,
  consecutive_failures: 0,
  last_manual_run_at_ms: null,
  state_version: 0,
  state_digest: "",
  created_at_ms: 1,
  updated_at_ms: 1,
  archived_at_ms: null,
};

const revision = (id: string): Revision => ({
  id,
  automation_id: "auto-1",
  owner_user_id: "u1",
  revision_seq: 0,
  approval_status: "pending",
  definition_digest: `v2:sha256:${id}`,
  context_tree_digest: `tree-${id}`,
  ...place,
  provider_account_id: "acct",
  approved_by_user_id: null,
  approved_at_ms: null,
  rejected_by_user_id: null,
  rejected_at_ms: null,
  created_at_ms: 1,
});

/** One automation's actor, driven as the host would. */
class Host {
  state: AutomationState | null = null;
  effects: readonly EffectIntent[] = [];
  wakes: readonly number[] = [];
  now = 1_000;
  private version = 0;
  private ids = 0;

  run(input: AutomationInput): Json {
    const op = `op-${this.version}`;
    const next = proposeAutomation(
      { actorId: "automation:auto-1", version: this.version, state: this.state },
      op,
      input,
      this.now,
    );
    this.version += 1;
    if (next.state === undefined || !("automation" in next.state))
      throw new Error("no automation state");
    this.state = next.state;
    this.effects = next.effects;
    this.wakes = next.wakes.map((wake) => wake.atMs);
    const result = this.state.results.find((other) => other.op === op);
    if (result?.error != null && result.error !== "") throw new Error(result.error);
    return result?.value ?? null;
  }

  get auto(): Automation {
    if (this.state === null) throw new Error("no state");
    return this.state.automation;
  }

  phase(id: string): RunPhase | undefined {
    return this.state?.runs.find((run) => run.id === id)?.state;
  }

  stage(id: string, head: string | null = null): Json {
    return this.run({
      type: "stage",
      automation,
      revision: revision(id),
      title: "Daily",
      description: "",
      expected_head: head,
      max_pending: 3,
      operation_id: `stage-${id}`,
      request_hash: id,
      now_ms: this.now,
    });
  }

  challenge(action: Challenge["action"], id: string | null, change: Partial<Challenge> = {}) {
    const challenge: Challenge = {
      challenge_id: `c${this.version}`,
      automation_id: "auto-1",
      owner_user_id: "u1",
      kind: "challenge",
      action,
      revision_id: id,
      expected_definition_digest: `v2:sha256:${id ?? this.auto.active_revision_id}`,
      expected_context_tree_digest: `tree-${id}`,
      expected_pause_epoch: this.auto.pause_epoch,
      expected_state: this.auto.state,
      operation_id: "",
      browser_session_id: "browser",
      token_sha256: "hash",
      state: "pending",
      expires_at_ms: this.now + 100,
      consumed_at_ms: null,
      created_at_ms: this.now,
      ...change,
    };
    this.run({ type: "challenge", challenge });
    return challenge;
  }

  confirm(
    challenge: Challenge,
    change: Partial<Extract<AutomationInput, { type: "confirm" }>> = {},
  ) {
    return this.run({
      type: "confirm",
      challenge_id: challenge.challenge_id,
      owner_user_id: "u1",
      action: challenge.action,
      token_sha256: "hash",
      browser_session_id: "browser",
      operation_id: "op",
      expected_revision_id: challenge.revision_id,
      expected_definition_digest: challenge.expected_definition_digest,
      expected_context_tree_digest: challenge.expected_context_tree_digest,
      expected_pause_epoch: challenge.expected_pause_epoch,
      next: slot(2_000),
      now_ms: this.now,
      ...change,
    });
  }

  approve(id: string, at = 2_000) {
    this.stage(id);
    this.confirm(this.challenge("approve", id), { next: slot(at) });
  }

  /** Take the due slot. */
  slot(change: Partial<Extract<AutomationInput, { type: "slot" }>> = {}): Json {
    const at = this.auto.next_slot_at_ms ?? 0;
    this.now = Math.max(this.now, at + 5);
    this.ids += 1;
    return this.run({
      type: "slot",
      run_id: `r${this.ids}`,
      expected_revision_id: this.auto.active_revision_id ?? "",
      expected_pause_epoch: this.auto.pause_epoch,
      expected: slot(at),
      nominal: slot(at),
      next: slot(at + 1_000),
      next_on_skip: null,
      claim: true,
      overlap_policy: "skip",
      capacity: free,
      now_ms: this.now,
      ...change,
    });
  }

  claim(run_id: string, capacity = free): Json {
    return this.run({ type: "claim", run_id, capacity, now_ms: this.now });
  }

  start(run_id: string) {
    this.claim(run_id);
    this.run({ type: "start", run_id, now_ms: this.now });
    const effects = this.effects;
    this.run({
      type: "bind",
      run_id,
      expected_pause_epoch: this.auto.pause_epoch,
      session_id: `s-${run_id}`,
      turn_id: `t-${run_id}`,
      worker_epoch: "w",
      command_id: "c",
      provider_generation_digest: "d",
      target_executor_digest: "d",
      workspace_incarnation_id: "i",
      base_state_version: 0,
      now_ms: this.now,
    });
    return effects;
  }

  settle(
    run_id: string,
    state: RunPhase,
    change: Partial<Extract<AutomationInput, { type: "settle" }>> = {},
  ): Json {
    return this.run({
      type: "settle",
      run_id,
      state,
      max_consecutive_failures: 2,
      headline: "Done",
      unstructured: false,
      error_code: null,
      error_detail: null,
      committed_state_version: null,
      state_digest: null,
      state_disposition: null,
      notify_category: null,
      notify_expires_at_ms: null,
      next: null,
      update_schedule_anchor: false,
      now_ms: this.now,
      ...change,
    });
  }
}

const approved = () => {
  const host = new Host();
  host.approve("a1");
  return host;
};

test("an approval activates exactly the confirmed revision and asks for a wake", () => {
  const host = new Host();
  host.stage("a1");
  host.stage("a2");
  const challenge = host.challenge("approve", "a2");
  for (const [change, code] of [
    [{ token_sha256: "other" }, "challenge_token_invalid"],
    [{ browser_session_id: "other" }, "challenge_session_mismatch"],
    [{ owner_user_id: "u2" }, "automation_not_found"],
    [{ action: "archive" }, "challenge_action_mismatch"],
    [{ expected_definition_digest: "x" }, "revision_digest_changed"],
    [{ expected_revision_id: "a1" }, "revision_mismatch"],
    [{ expected_pause_epoch: 1 }, "automation_state_changed"],
    [{ now_ms: 5_000 }, "challenge_expired"],
  ] as const)
    expect(() => host.confirm(challenge, change)).toThrow(code);
  expect(host.auto.state).toBe("pending_approval");

  host.confirm(challenge);
  expect(host.wakes).toEqual([2_005]);
  expect(host.auto).toMatchObject({ state: "active", active_revision_id: "a2" });
  expect(host.state?.revisions.map((other) => other.approval_status)).toEqual([
    "superseded",
    "approved",
  ]);
  expect(() => host.confirm(challenge)).toThrow("challenge_already_used");
  const intent = host.challenge("archive", null, { kind: "intent" });
  expect(() => host.confirm(intent)).toThrow("browser_approval_required");
});

test("a revision whose Agent edit was lost cannot be approved; the active one runs on", () => {
  const host = approved();
  host.stage("a2", "a1");
  const challenge = host.challenge("approve", "a2");
  host.run({ type: "restage_needed", revision_id: "a2", reason: "agent_not_saved", now_ms: 1 });
  expect(() => host.confirm(challenge)).toThrow("revision_needs_restage");
  expect(host.auto.active_revision_id).toBe("a1");
  expect(host.slot()).toMatchObject({ outcome: "admitted" });

  expect(() => host.stage("a3", "a1")).toThrow("agent_conflict");
  host.stage("a3", "a2");
  expect(host.auto.restage_reason).toBeNull();
  host.run({ type: "unstage", revision_id: "a3", previous: null, now_ms: 1 });
  expect(host.auto.pending_revision_id).toBeNull();
  expect(host.state?.revisions.map((other) => other.id)).toEqual(["a1", "a2"]);
});

test("a slot is taken once, and a stale view of the schedule takes nothing", () => {
  const host = approved();
  expect(host.slot({ expected: slot(1) })).toEqual({ outcome: "stale_snapshot" });
  expect(host.slot()).toMatchObject({ outcome: "admitted", run_id: "r2" });
  expect(host.auto).toMatchObject({ last_scheduled_slot_ms: 2_000, next_slot_at_ms: 3_000 });
  expect(host.slot({ nominal: slot(2_000) })).toEqual({ outcome: "slot_already_claimed" });
  expect(host.slot({ claim: false })).toEqual({ outcome: "advanced" });
  expect(host.state?.runs).toHaveLength(1);
});

test("overlap skips, queues one, or cancels the previous run", () => {
  const host = approved();
  host.slot();
  host.start("r1");
  expect(host.slot({ next_on_skip: slot(9_000) })).toMatchObject({ outcome: "skipped_overlap" });
  expect(host.auto.next_slot_at_ms).toBe(9_000);
  expect(host.slot({ overlap_policy: "queue_one" })).toMatchObject({ outcome: "queued_followup" });
  host.slot({ overlap_policy: "queue_one" });
  expect(host.phase("r4")).toBe("skipped");
  expect(host.slot({ overlap_policy: "cancel_previous" })).toMatchObject({
    stopping_previous_run_id: "r1",
  });
  expect([host.phase("r1"), host.phase("r3"), host.phase("r5")]).toEqual([
    "stopping",
    "cancelled",
    "queued_followup",
  ]);
  // The replacement waits until the Machine confirmed the stop.
  expect(host.settle("r1", "cancelled")).toMatchObject({ promoted_followup_run_id: "r5" });
  expect(host.claim("r5")).toBe(false);
  expect(host.state?.runs.at(-1)?.defer_reason).toBe("pending_stop_fence");
  expect(host.run({ type: "fence_confirmed", run_id: "r1", now_ms: 1 })).toBe(true);
  host.now += 60_000;
  host.run({ type: "readmit", run_id: "r5", capacity: free, backoff_ms: 0, now_ms: host.now });
  expect(host.claim("r5")).toBe(true);
});

test("runs of other automations count towards the limits", () => {
  const host = approved();
  const full = { ...free, other_runs: 4 };
  expect(host.slot({ capacity: full })).toMatchObject({ reason: "global_concurrency_limit" });
  const busy = { ...free, other_account_runs: 1 };
  const readmit = { type: "readmit", run_id: "r1", backoff_ms: 1, now_ms: host.now } as const;
  expect(host.run({ ...readmit, capacity: busy })).toBe(false);
  expect(host.state?.runs[0]).toMatchObject({
    defer_reason: "account_concurrency_limit",
    deferred_until_ms: host.now + 60_000,
    defer_expires_at_ms: host.now + 30 * 60_000,
  });
  expect(host.run({ ...readmit, capacity: free })).toBe(true);
  expect(host.claim("r1", full)).toBe(false);
  expect(host.phase("r1")).toBe("deferred_capacity");
});

test("a run proposes one prompt, whatever becomes of it", () => {
  const host = approved();
  host.slot();
  expect(host.start("r1")).toMatchObject([
    { class: "unverifiable", effectId: "r1:start", payload: { kind: "automation.start_run" } },
  ]);
  const payload = { effectId: "r1:start", kind: "automation.start_run", outcome: "unknown" };
  host.run({ type: "matrix.effect", payload: { ...payload, result: null } });
  expect(host.effects).toEqual([]);
  expect(host.run({ type: "start", run_id: "r1", now_ms: 1 })).toBe(false);
  expect(host.effects).toEqual([]);
});

test("a pause cancels waiting runs, stops live ones and keeps the circuit latched", () => {
  const host = approved();
  host.slot();
  host.start("r1");
  host.slot({ overlap_policy: "queue_one" });
  const op = { operation_id: "p", request_hash: "h", now_ms: host.now };
  const caller = { execution_machine_id: "m2", runtime_machine_id: "m2" };
  expect(() => host.run({ type: "pause", caller, ...op })).toThrow("cross_machine_denied");
  host.run({ type: "pause", caller: place, ...op });
  expect([host.phase("r1"), host.phase("r2")]).toEqual(["stopping", "cancelled"]);
  expect(host.state?.fences).toMatchObject([{ run_id: "r1", machine_id: "m1" }]);
  expect(host.auto).toMatchObject({ state: "paused", pause_epoch: 1, next_due_at_ms: null });
  expect(host.state?.receipts.at(-1)).toMatchObject({ operation_id: "p", request_hash: "h" });
  host.confirm(host.challenge("resume_circuit", null), { expected_revision_id: null });
  expect(host.auto).toMatchObject({ state: "active", next_slot_at_ms: 2_000 });
});

test("repeated failures open the circuit until a person resumes it", () => {
  const host = approved();
  host.slot();
  host.start("r1");
  expect(host.settle("r1", "failed")).toMatchObject({ circuit_opened: false });
  expect(host.settle("r1", "failed")).toMatchObject({ settled: false });
  host.slot();
  host.start("r2");
  host.slot({ overlap_policy: "queue_one" });
  expect(host.settle("r2", "failed", { next: slot(9_000) })).toMatchObject({
    circuit_opened: true,
    promoted_followup_run_id: null,
  });
  expect(host.auto).toMatchObject({ state: "circuit_open", next_slot_at_ms: null });
  expect(host.phase("r3")).toBe("cancelled");
  host.run({ type: "pause", caller: null, operation_id: "p", request_hash: "", now_ms: 1 });
  expect(host.auto.circuit_open_latched).toBe(true);
});

test("only the run of the current approval moves the schedule and the state forward", () => {
  const host = approved();
  host.slot({ next: null });
  host.start("r1");
  host.approve("a2", 3_000);
  host.settle("r1", "completed", {
    next: slot(9_000),
    update_schedule_anchor: true,
    committed_state_version: 3,
    state_digest: "sd",
  });
  expect(host.auto).toMatchObject({ next_slot_at_ms: 3_000, state_version: 3, state_digest: "sd" });
  host.slot({ next: null });
  host.start("r2");
  host.settle("r2", "completed", { next: slot(9_000), update_schedule_anchor: true });
  expect(host.auto).toMatchObject({ next_slot_at_ms: 9_000, schedule_anchor_ms: host.now });
});

test("an owner's manual run is limited in rate and place, and remembered", () => {
  const host = approved();
  const now = (run_id: string, caller: typeof place | null = null) =>
    host.run({
      type: "run_now",
      run_id,
      caller,
      min_interval_ms: 100,
      overlap_policy: "skip",
      capacity: free,
      operation_id: run_id,
      request_hash: "h",
      now_ms: host.now,
    });
  const away = { execution_machine_id: "m2", runtime_machine_id: "m2" };
  expect(now("x", away)).toMatchObject({ reason: "cross_machine_denied" });
  expect(now("m1")).toMatchObject({ outcome: "admitted" });
  expect(now("m2")).toEqual({ outcome: "rate_limited", retry_after_ms: 100 });
  expect(host.state?.receipts.at(-1)).toMatchObject({
    operation_id: "m1",
    value: { outcome: "admitted", run_id: "m1" },
  });
});

test("a result is reported by its own turn and notifies each browser once", () => {
  const host = approved();
  host.slot();
  host.start("r1");
  const report = { type: "report", run_id: "r1", headline: "News", now_ms: 1 } as const;
  expect(host.run({ ...report, turn_id: "other" })).toBe(false);
  expect(host.run({ ...report, turn_id: "t-r1" })).toBe(true);
  expect(host.run({ type: "seen", run_id: "r1", now_ms: 1 })).toBe("not_terminal");
  const notify = { notify_category: "completed", notify_expires_at_ms: 9_999, headline: null };
  host.settle("r1", "completed", notify);
  const notice = { run_id: "r1", category: "completed", headline: "News", expires_at_ms: 9_999 };
  expect(host.effects).toMatchObject([{ payload: { kind: "automation.notify", ...notice } }]);
  const targets = [{ endpoint_sha256: "e1", generation: 2 }];
  const payload = { effectId: "e", kind: "automation.notify", outcome: "applied" };
  host.run({ type: "matrix.effect", payload: { ...payload, result: { ...notice, targets } } });
  expect(host.effects).toMatchObject([
    { class: "idempotent", payload: { kind: "automation.push", ...notice, ...targets[0] } },
  ]);
  expect(host.run({ type: "seen", run_id: "r1", now_ms: 1 })).toBe("marked");
  expect(host.run({ type: "seen", run_id: "r1", now_ms: 1 })).toBe("already_seen");
});

test("a wake pokes the host once, and an outdated one does nothing", () => {
  const host = approved();
  host.now = 2_005;
  host.run({ type: "matrix.wake", atMs: 1_500, payload: null });
  expect(host.effects).toEqual([]);
  host.run({ type: "matrix.wake", atMs: 2_005, payload: null });
  expect(host.effects).toMatchObject([
    { class: "idempotent", payload: { kind: "automation.due" } },
  ]);
  // A missed slot is the host's to judge; nothing repeats by itself.
  expect(host.wakes).toEqual([]);
  host.run({ type: "matrix.wake", atMs: 2_005, payload: null });
  expect(host.effects).toEqual([]);
});

test("old runs are forgotten, those nobody has seen last", () => {
  const host = approved();
  host.slot();
  host.start("r1");
  host.settle("r1", "completed");
  host.slot();
  host.start("r2");
  for (let i = 0; i < 120; i += 1) host.slot();
  const runs = host.state?.runs ?? [];
  expect(runs).toHaveLength(101);
  expect(runs.slice(0, 2).map((run) => run.id)).toEqual(["r1", "r2"]);
  expect(JSON.stringify(host.state).length).toBeLessThan(130_000);
});

test("an import never replaces an actor's own state", () => {
  const host = approved();
  if (host.state === null) throw new Error("no state");
  const imported = structuredClone(host.state);
  host.slot();
  host.run({ type: "import", state: imported });
  expect(host.state?.runs).toHaveLength(1);
});

test("the checked-in Pack matches its source", async () => {
  expect(readFileSync(packPath, "utf8")).toBe(await buildAutomationPack());
});
