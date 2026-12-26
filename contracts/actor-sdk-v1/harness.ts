import type {
  ActorMessage,
  ActorSnapshot,
  ActorSpec,
  BudgetSettlement,
  EffectRecord,
  LogEntry,
  ReceiptOutcome,
  ResourceBinding,
  ResourceChange,
  TransitionEnvelope,
  WakeTimer,
} from "./types.ts";
import {
  ActorSdkValidationError,
  canonicalJson,
  validateIdentifier,
  validateNonnegativeInteger,
  validateTransition,
} from "./transition.ts";
import { canAutoRetryEffect, computeBudgetSettlement } from "./effects.ts";

export interface HarnessOptions<TState> extends ActorSpec<TState> {
  readonly dailyCapMinor: number;
  readonly nowMs?: number;
}
export interface CommitReceipt {
  readonly version: number;
  readonly opId: string;
  readonly replay: boolean;
}
const day = (ms: number) => Math.floor(ms / 86_400_000);

/** One actor, fixed Home epoch and scope. All observable records are detached copies. */
export class ActorTestHarness<TState> {
  private current: ActorSnapshot<TState>;
  private now: number;
  private readonly cap: number;
  private readonly history: LogEntry[] = [];
  private readonly seen = new Map<string, { request: string; version: number }>();
  private readonly pending: ActorMessage[] = [];
  private timers: WakeTimer[] = [];
  private bindings = new Map<string, ResourceBinding>();
  private readonly records = new Map<string, EffectRecord>();
  private readonly reservationDays = new Map<string, number>();
  private readonly spend = new Map<number, number>();
  private held = 0;
  constructor(options: HarnessOptions<TState>) {
    validateIdentifier("actorId", options.actorId);
    validateNonnegativeInteger("dailyCapMinor", options.dailyCapMinor);
    this.cap = options.dailyCapMinor;
    this.now = options.nowMs ?? 0;
    validateNonnegativeInteger("nowMs", this.now);
    canonicalJson(options.initialState, "initialState");
    this.current = {
      actorId: options.actorId,
      version: 0,
      state: structuredClone(options.initialState),
    };
  }
  get snapshot(): ActorSnapshot<TState> {
    return structuredClone(this.current);
  }
  get log(): readonly LogEntry[] {
    return structuredClone(this.history);
  }
  get outbox(): readonly ActorMessage[] {
    return structuredClone(this.pending);
  }
  get wakes(): readonly WakeTimer[] {
    return structuredClone(this.timers);
  }
  get effects(): readonly EffectRecord[] {
    return structuredClone([...this.records.values()]);
  }
  get resources(): readonly ResourceBinding[] {
    return structuredClone([...this.bindings.values()]);
  }
  get budget(): {
    readonly dailyCapMinor: number;
    readonly reservedMinor: number;
    readonly settledMinor: number;
  } {
    return {
      dailyCapMinor: this.cap,
      reservedMinor: this.held,
      settledMinor: this.spend.get(day(this.now)) ?? 0,
    };
  }

  private stageResources(changes: readonly ResourceChange[]) {
    const staged = new Map(this.bindings);
    for (const change of changes) {
      if (change.type === "release") {
        const old = staged.get(change.resourceId);
        if (old === undefined || old.released)
          throw new ActorSdkValidationError(
            "resourceId",
            "identify an unreleased binding",
            change.resourceId,
          );
        if (old.generation !== change.generation)
          throw new ActorSdkValidationError(
            "generation",
            "match the current binding generation",
            change.generation,
          );
        if (old.bindingKey !== change.bindingKey)
          throw new ActorSdkValidationError(
            "bindingKey",
            "match the current resource scope",
            change.bindingKey,
          );
        staged.set(change.resourceId, { ...old, released: true });
        continue;
      }
      const b = change.binding;
      const old = staged.get(b.resourceId);
      if (old !== undefined && !old.released && old.expiresAtMs > this.now)
        throw new ActorSdkValidationError(
          "resourceId",
          "be released or expired before replacement",
          b.resourceId,
        );
      if (b.expiresAtMs <= this.now)
        throw new ActorSdkValidationError("expiresAtMs", "be in the future", b.expiresAtMs);
      staged.set(b.resourceId, {
        ...b,
        ownerActorId: this.current.actorId,
        generation: (old?.generation ?? 0) + 1,
        released: false,
      });
    }
    return staged;
  }

  /** Replay precedes version admission. No queue or ledger changes until all checks pass. */
  commit(envelope: TransitionEnvelope<TState>): CommitReceipt {
    const request = validateTransition(envelope);
    const t = structuredClone(envelope);
    const { actorId, expectedVersion, opId } = t;
    if (actorId !== this.current.actorId)
      throw new ActorSdkValidationError("actorId", "match the harness actor", actorId);
    const prior = this.seen.get(opId);
    if (prior !== undefined) {
      if (request !== prior.request)
        throw new ActorSdkValidationError("opId", "replay the identical payload", opId);
      return { opId, version: prior.version, replay: true };
    }
    if (expectedVersion !== this.current.version)
      throw new ActorSdkValidationError(
        "expectedVersion",
        `equal ${this.current.version}`,
        expectedVersion,
      );
    const bindings = this.stageResources(t.resources);
    const holds = new Map(t.reservations.map((r) => [r.effectId, r.reservedMinor]));
    let held = this.held;
    const prepared = t.effects.map((intent): EffectRecord => {
      if (this.records.has(intent.effectId))
        throw new ActorSdkValidationError("effectId", "be unused", intent.effectId);
      const reservedMinor = holds.get(intent.effectId) ?? 0;
      if (reservedMinor > this.cap - this.budget.settledMinor - held)
        throw new ActorSdkValidationError(
          "reservedMinor",
          "fit the remaining daily budget",
          reservedMinor,
        );
      held += reservedMinor;
      return {
        ...intent,
        reservedMinor,
        execution: "prepared",
        outcome: "not_sent",
        mayHaveSent: false,
        attemptGeneration: 0,
        sentGeneration: null,
        settlement: null,
      };
    });
    const version = expectedVersion + 1;
    this.current = {
      actorId,
      version,
      state: t.state === undefined ? this.current.state : t.state,
    };
    this.history.push({ opId, version, atMs: this.now, events: t.events });
    this.seen.set(opId, { request, version });
    for (const message of t.messages) this.pending.push(message);
    for (const wake of t.wakes) this.timers.push(wake);
    this.bindings = bindings;
    this.held = held;
    for (const effect of prepared) {
      this.records.set(effect.effectId, effect);
      this.reservationDays.set(effect.effectId, day(this.now));
    }
    return { opId, version, replay: false };
  }

  deliverPendingMessages(): readonly ActorMessage[] {
    return this.pending.splice(0);
  }
  advanceClockAndFireWakes(nowMs: number): readonly WakeTimer[] {
    validateNonnegativeInteger("nowMs", nowMs);
    if (nowMs < this.now) throw new ActorSdkValidationError("nowMs", "never move backwards", nowMs);
    this.now = nowMs;
    const due = this.timers.filter((w) => w.atMs <= nowMs);
    this.timers = this.timers.filter((w) => w.atMs > nowMs);
    return due.sort((a, b) => a.atMs - b.atMs);
  }
  /** Expired bindings remain visible for cleanup until released or replaced. */
  listUnreleasedResources(): ResourceBinding[] {
    return this.resources.filter((b) => !b.released);
  }

  private active(effectId: string, generation: number) {
    const record = this.records.get(effectId);
    if (record === undefined || record.settlement !== null)
      throw new ActorSdkValidationError("effectId", "identify an unsettled effect", effectId);
    if (record.attemptGeneration !== generation)
      throw new ActorSdkValidationError(
        "attemptGeneration",
        "match the current attempt",
        generation,
      );
    return record;
  }

  /** Simulate the host starting a worker and claiming its one send before dispatch. */
  dispatchEffect(effectId: string, previousGeneration: number): number {
    const effect = this.active(effectId, previousGeneration);
    if (!canAutoRetryEffect(effect))
      throw new ActorSdkValidationError("execution", "allow a new attempt", effect.execution);
    const generation = previousGeneration + 1;
    this.records.set(effectId, {
      ...effect,
      execution: "running",
      outcome: "unknown",
      mayHaveSent: true,
      attemptGeneration: generation,
      sentGeneration: generation,
    });
    return generation;
  }
  workerLost(effectId: string, generation: number): void {
    const effect = this.active(effectId, generation);
    if (effect.execution !== "running")
      throw new ActorSdkValidationError("execution", "be running", effect.execution);
    this.records.set(effectId, {
      ...effect,
      execution: effect.class === "unverifiable" ? "abandoned" : "worker_lost",
    });
  }

  /** Simulate a Provider proof. Retain the original hold and possible-send history. */
  reconcileRetry(effectId: string, generation: number, proof: "idempotent" | "not_applied"): void {
    const effect = this.active(effectId, generation);
    if (
      effect.execution !== "worker_lost" ||
      effect.sentGeneration !== generation ||
      !(
        (effect.class === "idempotent" && proof === "idempotent") ||
        (effect.class === "authoritative" && proof === "not_applied")
      )
    )
      throw new ActorSdkValidationError("proof", "match a lost worker's recovery contract", proof);
    this.records.set(effectId, {
      ...effect,
      execution: "prepared",
      outcome: proof === "idempotent" ? "unknown" : "not_applied",
    });
  }

  /** Class 3 abandonment requires a verified external receipt reference. */
  settleEffect(
    effectId: string,
    generation: number,
    outcome: ReceiptOutcome,
    actualMinor: number,
    evidenceRef?: string,
  ): BudgetSettlement {
    const effect = this.active(effectId, generation);
    if (!["applied", "not_applied", "partially_applied"].includes(outcome))
      throw new ActorSdkValidationError("outcome", "be a conclusive receipt", outcome);
    if (effect.execution === "abandoned") validateIdentifier("evidenceRef", evidenceRef ?? "");
    else if (effect.execution !== "running" && effect.execution !== "worker_lost")
      throw new ActorSdkValidationError("execution", "have a dispatched attempt", effect.execution);
    const settlement = computeBudgetSettlement(effect.reservedMinor, actualMinor);
    const reservedDay = this.reservationDays.get(effectId);
    if (reservedDay === undefined)
      throw new ActorSdkValidationError("effectId", "have a reservation day", effectId);
    const total = (this.spend.get(reservedDay) ?? 0) + actualMinor;
    validateNonnegativeInteger("settledMinor", total);
    this.spend.set(reservedDay, total);
    this.held -= effect.reservedMinor;
    this.records.set(effectId, { ...effect, execution: "stopped", outcome, settlement });
    return { ...settlement };
  }
}
