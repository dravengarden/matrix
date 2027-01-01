// The live TaskSummary list for one session: subagents (timeline +
// reconciliation authority), Calls (the polled ledger) and pending call
// admissions. Shared by the transcript rows, the bar and the inspector.

import { jsonValueEqual } from "./sessionIdentity";
import { stopSessionTask } from "./api/sessionTasks";
import { mergeUnifiedTasks, refreshUnifiedTasks, useUnifiedTasks } from "./tasks/unifiedTasks";
import { useEffect, useMemo, useRef, useSyncExternalStore } from "react";
import {
  applySubagentAuthority,
  authoritativeSubagent,
  authorityOnlySubagents,
  buildTaskSummaries,
  callAnchorsOf,
  reconcileLoadedSubagents,
  type ReconciledBy,
  type TaskSummary,
  useAcknowledgements,
  useSessionAuthority,
} from "./backgroundTasks";
import { useCallApproval } from "./callApproval";
import { CallReadEpoch } from "./callReadEpoch";
import { derive, pendingPermissions, type RenderItem } from "./derive";
import {
  CALLS_PAGE,
  callActive,
  cancelCall,
  fetchAnchoredCall,
  onUnchangedCalls,
  type ManagedCallSummary,
  refreshCalls,
  useManagedCalls,
} from "./managedCalls";
import type { Envelope } from "./protocol";
import { useProviderLabels } from "./providerDisplayName";
import type { Subagent } from "./subagents";
import { useSettledState } from "./settledState";
import { cancelSubagent, useStoreSelector } from "./store";
import { streamingTimelineIdentity } from "./store/inbound";
import { usePeerWatches } from "./usePeerWatches";

// ---------------------------------------------------------------------------
// Stop outcomes (§6.2): Accepted -> Stopping -> the source confirms, or one of
// Rejected / Timed out (state kept) / Disconnected, each with a message.

export type StopOutcome = "stopping" | "rejected" | "timed_out" | "disconnected";

export interface StopState {
  outcome: StopOutcome;
  message: string | null;
  at: number;
}

export const STOP_TIMEOUT_MS = 30_000;

const stops = new Map<string, StopState>();
const EMPTY_STOPS: ReadonlyMap<string, StopState> = new Map();
let stopsSnapshot: ReadonlyMap<string, StopState> = EMPTY_STOPS;
const stopListeners = new Set<() => void>();

function emitStops(): void {
  stopsSnapshot = stops.size === 0 ? EMPTY_STOPS : new Map(stops);
  for (const listener of stopListeners) listener();
}

export function stopState(key: string): StopState | undefined {
  return stops.get(key);
}

export function setStopState(key: string, next: StopState | null): void {
  if (next === null) {
    if (!stops.delete(key)) return;
  } else {
    stops.set(key, next);
  }
  emitStops();
}

export function useStopStates(): ReadonlyMap<string, StopState> {
  return useSyncExternalStore(
    (listener) => {
      stopListeners.add(listener);
      return (): void => {
        stopListeners.delete(listener);
      };
    },
    () => stopsSnapshot,
    () => EMPTY_STOPS,
  );
}

export const STOP_MESSAGE: Record<StopOutcome, string> = {
  stopping: "Stopping…",
  rejected: "Stop was rejected",
  timed_out: "Timed out, still running",
  disconnected: "Disconnected: Stop was not sent",
};

/** Ask the source to stop a task. Recording the request is not proof that it
 *  stopped: the row keeps the source state until the source confirms. */
export function requestTaskStop(
  sessionId: string,
  task: Pick<TaskSummary, "key" | "source" | "subagent" | "call" | "unified">,
  send: (sessionId: string, child: string) => boolean = cancelSubagent,
): void {
  const at = Date.now();
  if (task.unified) {
    if (task.unified.stop_capability !== "supported") return;
    setStopState(task.key, { outcome: "stopping", message: null, at });
    void stopSessionTask(sessionId, task.unified, crypto.randomUUID()).then(() => {
      refreshUnifiedTasks(sessionId);
    }).catch((error: unknown) => {
      setStopState(task.key, {
        outcome: navigator.onLine === false ? "disconnected" : "rejected",
        message: error instanceof Error ? error.message : null,
        at: Date.now(),
      });
      refreshUnifiedTasks(sessionId);
    });
  } else if (task.source === "subagent" && task.subagent) {
    if (!send(sessionId, task.subagent.id)) {
      setStopState(task.key, { outcome: "disconnected", message: null, at });
      return;
    }
    setStopState(task.key, { outcome: "stopping", message: null, at });
  } else if (task.source === "call" && task.call) {
    setStopState(task.key, { outcome: "stopping", message: null, at });
    const call = task.call;
    void cancelCall(call.placement.parent_session_id, call.call_id).then(() => {
      refreshCalls(call.placement.parent_session_id);
    }).catch((error: unknown) => {
      setStopState(task.key, {
        outcome: navigator.onLine === false ? "disconnected" : "rejected",
        message: error instanceof Error ? error.message : null,
        at: Date.now(),
      });
    });
  }
}

// ---------------------------------------------------------------------------

export interface BackgroundTasks {
  /** Transcript items with reconciled subagent content. */
  items: RenderItem[];
  tasks: TaskSummary[];
  byKey: ReadonlyMap<string, TaskSummary>;
  calls: ManagedCallSummary[];
  callsObservedAt: number | null;
  callsError: string | null;
  refreshCalls: () => void;
  /** Anchored Calls outside the listed page whose ledger answer is pending. */
  unresolvedCalls: ReadonlySet<string>;
  /** The legacy aggregate (`SessionMeta.background_tasks`). */
  backgroundActivity: number;
}

const EMPTY_TIMELINE: Envelope[] = [];

/** Subagent snapshots, Call anchors and the worker boundaries that fence them. */
function isBackgroundEnvelope(envelope: Envelope): boolean {
  if (envelope.kind === "lifecycle") return true;
  if (envelope.kind !== "update") return false;
  const kind = envelope.update.sessionUpdate;
  return (
    kind === "cowboy_subagent" ||
    kind === "cowboy_call_anchor" ||
    kind === "tool_call" ||
    kind === "tool_call_update"
  );
}

function isPermissionEnvelope(envelope: Envelope): boolean {
  return envelope.kind === "permission_request" || envelope.kind === "permission_resolved" ||
    envelope.kind === "turn_end" || envelope.kind === "lifecycle" ||
    (envelope.kind === "update" && envelope.update.sessionUpdate === "tool_call_update");
}

/** Reuse the projected inputs on ordinary streaming. Unknown ancestry (history
 * joins, corrections, eviction) must be checked rather than trusting endpoints. */
export function createBackgroundTimelineSelector(providedItems: boolean) {
  let previous = EMPTY_TIMELINE;
  let slice = { background: EMPTY_TIMELINE, permissions: EMPTY_TIMELINE };
  return (timeline: Envelope[]) => {
    if (timeline === previous) return slice;
    const identity = streamingTimelineIdentity.get(previous);
    if (identity && identity === streamingTimelineIdentity.get(timeline)) {
      previous = timeline;
      return slice;
    }
    const background = providedItems ? EMPTY_TIMELINE : timeline.filter(isBackgroundEnvelope);
    const permissions = timeline.filter(isPermissionEnvelope);
    const same = (a: Envelope[], b: Envelope[]) =>
      a.length === b.length && a.every((event, index) => event === b[index]);
    const nextBackground = same(background, slice.background) ? slice.background : background;
    const nextPermissions = same(permissions, slice.permissions) ? slice.permissions : permissions;
    if (nextBackground !== slice.background || nextPermissions !== slice.permissions) {
      slice = { background: nextBackground, permissions: nextPermissions };
    }
    previous = timeline;
    return slice;
  };
}

/** Subagent rows carry `Stopping` only while the source has not confirmed. */
function settleStops(tasks: readonly TaskSummary[], states: ReadonlyMap<string, StopState>, now: number): void {
  for (const task of tasks) {
    const stop = states.get(task.key);
    if (!stop) continue;
    const confirmed = task.group !== "active" && task.group !== "waiting" &&
      task.group !== "needs_you" && task.group !== "stopping";
    if (confirmed) {
      setStopState(task.key, null);
    } else if (stop.outcome === "stopping" && now - stop.at >= STOP_TIMEOUT_MS) {
      setStopState(task.key, { outcome: "timed_out", message: null, at: now });
    }
  }
}

const EMPTY_CALLS: ManagedCallSummary[] = [];
const NO_CALL_IDS: ReadonlySet<string> = new Set();

const anchoredInvalidationListeners = new Set<(parent: string, ids?: readonly string[]) => void>();

/** Invalidate cached anchored Calls after Clear / Undo dismissal so terminal
 *  entries beyond the first ledger page re-check their dismissed status. */
export function invalidateAnchoredCalls(parent: string, ids?: readonly string[]): void {
  for (const listener of anchoredInvalidationListeners) listener(parent, ids);
}

/** Anchored Calls the first ledger page does not list. Absence from a full
 *  page proves nothing, so each is read by id: only a dismissal or a 404 removes
 *  its row. A shorter page is the whole ledger and needs no read. */
function useAnchoredCalls(
  sessionId: string,
  items: RenderItem[],
  listed: readonly ManagedCallSummary[],
  observedAt: number | null,
): { calls: ManagedCallSummary[]; unresolved: ReadonlySet<string> } {
  const [known, setKnown] = useSettledState<ReadonlyMap<string, ManagedCallSummary | null>>(() => new Map());
  const reading = useRef(new Set<string>());
  const attempted = useRef(new CallReadEpoch());
  const lastPoll = useRef(0);
  const session = useRef(sessionId);
  session.current = sessionId;
  const missing = useMemo(() => {
    if (observedAt === null || listed.length < CALLS_PAGE) return [];
    const ids = new Set(listed.map((call) => call.call_id));
    return [...callAnchorsOf(items).keys()].filter((id) => !ids.has(id));
  }, [items, listed, observedAt]);
  useEffect(() => {
    const readMissing = (at: number | null) => {
      for (const id of missing) {
        const call = known.get(id);
        const settled = call === null || (call !== undefined && !callActive(call.state));
        if (settled || reading.current.has(id)) continue;
        // Updating `known` reruns this effect. Only a new ledger observation
        // should retry an active call, never its own fetch completion.
        if (!attempted.current.claim(sessionId, at, id)) continue;
        reading.current.add(id);
        void fetchAnchoredCall(sessionId, id).then((next) => {
          if (session.current === sessionId) setKnown((previous) =>
            jsonValueEqual(previous.get(id), next) ? previous : new Map(previous).set(id, next));
        }).catch((error: unknown) => {
          console.warn("reading an anchored call failed", error);
        }).finally(() => reading.current.delete(id));
      }
    };
    if (observedAt !== null) readMissing(Math.max(observedAt, lastPoll.current));
    if (missing.length) return onUnchangedCalls((parent, at) => {
      if (sessionId !== parent) return;
      lastPoll.current = at;
      readMissing(at);
    });
    return undefined;
  }, [sessionId, missing, known, observedAt]);
  useEffect(() => {
    lastPoll.current = 0;
    setKnown((previous) => previous.size === 0 ? previous : new Map());
  }, [sessionId]);
  useEffect(() => {
    const onInvalidate = (parent: string, ids?: readonly string[]): void => {
      if (parent !== sessionId) return;
      attempted.current = new CallReadEpoch();
      setKnown((previous) => {
        if (previous.size === 0) return previous;
        if (!ids || ids.length === 0) return new Map();
        const next = new Map(previous);
        let changed = false;
        for (const id of ids) {
          if (next.delete(id)) changed = true;
        }
        return changed ? next : previous;
      });
    };
    anchoredInvalidationListeners.add(onInvalidate);
    return () => { anchoredInvalidationListeners.delete(onInvalidate); };
  }, [sessionId]);
  return useMemo(() => {
    if (missing.length === 0) return { calls: EMPTY_CALLS, unresolved: NO_CALL_IDS };
    return {
      calls: missing.flatMap((id) => {
        const call = known.get(id);
        return call ? [call] : [];
      }),
      unresolved: new Set(missing.filter((id) => !known.has(id))),
    };
  }, [known, missing]);
}

/** When the list is read again for a started call it does not name yet. */
const UNLISTED_READS_MS = [0, 1_000, 3_000];

export function useBackgroundTasks(
  sessionId: string,
  providedItems?: RenderItem[],
): BackgroundTasks {
  const hasProvidedItems = providedItems !== undefined;
  const selectTimeline = useMemo(() => createBackgroundTimelineSelector(hasProvidedItems), [hasProvidedItems]);
  const timeline = useStoreSelector((snapshot) => selectTimeline(snapshot.timelines.get(sessionId) ?? EMPTY_TIMELINE));
  const machines = useStoreSelector((snapshot) => snapshot.machines);
  const reportedActivity = useStoreSelector((snapshot) =>
    snapshot.sessionsById.get(sessionId)?.background_tasks ?? 0
  );
  const watches = usePeerWatches(sessionId);
  const watchTargets = useStoreSelector((snapshot) => watches.length ? snapshot.sessions : undefined);
  const watchTargetConfigs = useStoreSelector((snapshot) => watches.length ? snapshot.configOptions : undefined);
  const lastError = useStoreSelector((snapshot) => snapshot.lastError);
  const authority = useSessionAuthority(sessionId);
  // Without the transcript's own items (the Composer bar), derive only the
  // envelopes that shape background tasks: a full derive per streamed token
  // would double the Transcript's work.
  const derived = useMemo(
    () => providedItems ?? derive(timeline.background),
    [providedItems, timeline.background],
  );
  const items = useMemo(() => applySubagentAuthority(derived, authority), [derived, authority]);
  useEffect(() => {
    const subagents = derived.flatMap((item) => item.kind === "subagent" ? [item.subagent] : []);
    void reconcileLoadedSubagents(sessionId, subagents);
  }, [derived, sessionId, authority]);
  const pending = useMemo(() => pendingPermissions(timeline.permissions), [timeline.permissions]);
  const anchors = useMemo(() => callAnchorsOf(items), [items]);
  const { calls: listedCalls, observedAt, error, refresh } = useManagedCalls(sessionId, anchors.size > 0);
  // A settled list is read slowly. A call that just started is not in it yet,
  // so its row would be missing until the next read.
  const newest = [...anchors.keys()].at(-1);
  const unlisted = newest !== undefined && observedAt !== null &&
    !listedCalls.some((call) => call.call_id === newest);
  useEffect(() => {
    if (!unlisted) return undefined;
    const timers = UNLISTED_READS_MS.map((ms) => globalThis.setTimeout(refresh, ms));
    return () => { for (const timer of timers) globalThis.clearTimeout(timer); };
  }, [newest, unlisted, refresh]);
  // Task subtitles name a Provider from the Catalog; re-derive them when it loads.
  const catalog = useProviderLabels();
  const anchored = useAnchoredCalls(sessionId, items, listedCalls, observedAt);
  const calls = useMemo(
    () => anchored.calls.length === 0 ? listedCalls : [...listedCalls, ...anchored.calls],
    [anchored.calls, listedCalls],
  );
  const approval = useCallApproval(sessionId);
  const acknowledged = useAcknowledgements(sessionId);
  const stopStates = useStopStates();
  const unreachableMachines = useMemo(
    () => new Set(machines.filter((machine) => !machine.connected).map((machine) => machine.id)),
    [machines],
  );
  const unified = useUnifiedTasks(sessionId);
  const tasks = useMemo(() => {
    const subagents: {
      subagent: Subagent;
      anchorSeq: number | null;
      reconciledBy: ReconciledBy | null;
      reconciledAt: number | null;
    }[] = items.flatMap((item) => {
      if (item.kind !== "subagent") return [];
      const resolved = authoritativeSubagent(item.subagent, authority);
      return [{
        subagent: item.subagent,
        anchorSeq: resolved.anchorSeq ?? Number(item.key),
        reconciledBy: resolved.reconciledBy,
        reconciledAt: resolved.reconciledAt,
      }];
    });
    for (const subagent of authorityOnlySubagents(items, authority)) {
      const entry = authority?.entries.get(subagent.id);
      subagents.push({
        subagent,
        anchorSeq: entry?.anchorSeq ?? null,
        reconciledBy: entry?.reconciledBy ?? null,
        reconciledAt: entry?.reconciledAt ?? null,
      });
    }
    const stopping = new Set(
      [...stopStates].filter(([, stop]) => stop.outcome === "stopping").map(([key]) => key),
    );
    return mergeUnifiedTasks(buildTaskSummaries({
      subagents,
      calls,
      watches,
      ...(watchTargets ? { watchTargets } : {}),
      ...(watchTargetConfigs ? { watchTargetConfigs } : {}),
      callAnchors: new Map([...anchors].map(([id, anchor]) => [id, anchor.seq])),
      approval,
      pending,
      stopping,
      unreachableMachines,
      callsStale: error !== null && observedAt !== null,
      acknowledged,
    }), unified, items, acknowledged);
  }, [items, anchors, authority, unified, calls, approval, pending, stopStates, unreachableMachines, error, observedAt, acknowledged, catalog, watches, watchTargets, watchTargetConfigs]);
  const backgroundActivity = useMemo(() => {
    if (!unified) return reportedActivity;
    const admitted = new Set(tasks.flatMap((task) => task.unified ? [task.unified.task_id] : []));
    const excludedActive = unified.items.filter((row) =>
      !admitted.has(row.task_id) && ["queued", "starting", "running", "waiting_input", "stopping"].includes(row.status),
    ).length;
    return Math.max(0, reportedActivity - excludedActive);
  }, [unified, tasks, reportedActivity]);
  // A rejected subagent Stop surfaces as a session error while it waits.
  useEffect(() => {
    if (!lastError || lastError.sessionId !== sessionId) return;
    for (const [key, stop] of stopStates) {
      if (stop.outcome === "stopping" && key.startsWith("subagent:")) {
        setStopState(key, { outcome: "rejected", message: lastError.message, at: Date.now() });
      }
    }
  }, [lastError, sessionId, stopStates]);
  useEffect(() => {
    const now = Date.now();
    settleStops(tasks, stopStates, now);
    let earliestRemaining = Number.POSITIVE_INFINITY;
    for (const task of tasks) {
      const stop = stopStates.get(task.key);
      if (stop?.outcome === "stopping") {
        earliestRemaining = Math.min(earliestRemaining, Math.max(0, STOP_TIMEOUT_MS - (now - stop.at)));
      }
    }
    if (!Number.isFinite(earliestRemaining)) return undefined;
    const timer = globalThis.setTimeout(() => settleStops(tasks, stopStates, Date.now()), earliestRemaining);
    return () => globalThis.clearTimeout(timer);
  }, [tasks, stopStates]);
  const byKey = useMemo(() => new Map(tasks.map((task) => [task.key, task])), [tasks]);
  return useMemo(() => ({
    items,
    tasks,
    byKey,
    calls,
    callsObservedAt: observedAt,
    callsError: error,
    refreshCalls: refresh,
    unresolvedCalls: anchored.unresolved,
    backgroundActivity,
  }), [items, tasks, byKey, calls, observedAt, error, refresh, anchored.unresolved, backgroundActivity]);
}
