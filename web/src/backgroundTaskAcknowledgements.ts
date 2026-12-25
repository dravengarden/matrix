import { apiFetchStatus } from "./api/httpClient";
import { persisted, useStore } from "@cowboy/state-store";
import { useEffect, useMemo, useState, useSyncExternalStore } from "react";
import { createDualKeyStorage } from "./storageCompat";
import type { TaskSummary } from "./backgroundTaskSummaries";
import type { ManagedCallSummary } from "./managedCalls";
import type { Subagent } from "./subagents";

export function callHumanBlocker(call: ManagedCallSummary | undefined): boolean {
  return [
    "authentication_required",
    "native_login_required",
    "all_accounts_out_of_quota",
    "astra_max_approval_required",
    "preset_approval_required",
    "machine_offline",
  ].includes(call?.error?.code ?? "");
}

/** A failed result needs a person only with affirmative non-delivery evidence
 * or a typed human-only blocker. Pending and unknown notices are not proof. */
export function failureRequiresHuman(task: Pick<TaskSummary, "call" | "unified">): boolean {
  if (callHumanBlocker(task.call)) return true;
  if (task.unified) return task.unified.result_delivery === "undeliverable";
  const notice = task.call?.notice_delivery;
  return (
    !!notice &&
    notice.state === "unknown" &&
    ["parent_unavailable", "turn_not_completed"].includes(notice.reason ?? "")
  );
}

export function failureNeedsAttention(task: TaskSummary): boolean {
  return task.attention === "failed_unseen" && failureRequiresHuman(task);
}

export function subagentMarker(subagent: Subagent): string {
  return String(subagent.terminalSeq ?? subagent.observedSeq ?? subagent.revision);
}

// Device-local presentation state

// The local cache makes acknowledgement immediate; bootstrap merges account state.
const acknowledgements = persisted<string[]>("matrix:background-tasks:ack", [], {
  ...createDualKeyStorage("matrix:background-tasks:ack", "cowboy:background-tasks:ack"),
  serialize: (value) => JSON.stringify(value.slice(-500)),
  deserialize: (raw) => {
    try {
      const value: unknown = JSON.parse(raw);
      return Array.isArray(value)
        ? value.filter((entry): entry is string => typeof entry === "string")
        : [];
    } catch {
      return [];
    }
  },
});

export interface TaskAcknowledgement {
  task_key: string;
  marker: string;
}

// The account's acknowledgements per session, from the focused bootstrap.
const accountAcknowledgements = new Map<string, ReadonlySet<string>>();
let accountAcknowledgementsVersion = 0;
const accountListeners = new Set<() => void>();
// Accepted locally, not yet by the Controller; the next bootstrap retries.
const unsentAcknowledgements = new Map<string, TaskAcknowledgement[]>();

function entryOf(key: string, marker: string): string {
  return `${key}@${marker}`;
}

/** Child ids and markers are per session, so a local entry names its session. */
function sessionEntryOf(sessionId: string, entry: string): string {
  return `${sessionId}\n${entry}`;
}

type AcknowledgementTransport = (sessionId: string, ack: TaskAcknowledgement) => Promise<boolean>;

async function postAcknowledgement(sessionId: string, ack: TaskAcknowledgement): Promise<boolean> {
  const response = await apiFetchStatus(`/api/sessions/${encodeURIComponent(sessionId)}/tasks/acknowledge`, {
    expectedStatuses: [404, 405],
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(ack),
  });
  // A Controller older than the contract keeps this a device-local fact.
  return response.ok || response.status === 404 || response.status === 405;
}

let acknowledgementTransport: AcknowledgementTransport = postAcknowledgement;

/** Fixtures substitute the Controller. */
export function setAcknowledgementTransport(transport: AcknowledgementTransport | null): void {
  acknowledgementTransport = transport ?? postAcknowledgement;
}

function sendAcknowledgement(sessionId: string, ack: TaskAcknowledgement): void {
  const requeue = (): void => {
    unsentAcknowledgements.set(sessionId, [...(unsentAcknowledgements.get(sessionId) ?? []), ack]);
  };
  acknowledgementTransport(sessionId, ack)
    .then((accepted) => {
      if (!accepted) requeue();
    })
    .catch(requeue);
}

/** Apply a bootstrap's acknowledgements and retry what never landed. */
export function receiveTaskAcknowledgements(
  sessionId: string,
  rows: readonly TaskAcknowledgement[],
): void {
  const received = new Set(rows.map((row) => entryOf(row.task_key, row.marker)));
  const known = accountAcknowledgements.get(sessionId);
  accountAcknowledgements.set(sessionId, received);
  if (received.size !== (known?.size ?? 0) || [...received].some((entry) => !known?.has(entry))) {
    accountAcknowledgementsVersion += 1;
    for (const listener of accountListeners) listener();
  }
  const unsent = unsentAcknowledgements.get(sessionId) ?? [];
  unsentAcknowledgements.delete(sessionId);
  for (const ack of unsent) sendAcknowledgement(sessionId, ack);
  const remote = accountAcknowledgements.get(sessionId)!;
  for (const scoped of acknowledgements.get()) {
    if (!scoped.startsWith(sessionId + "\n")) continue;
    const entry = scoped.slice(sessionId.length + 1);
    if (remote.has(entry) || unsent.some((ack) => entryOf(ack.task_key, ack.marker) === entry))
      continue;
    const at = entry.lastIndexOf("@");
    if (at > 0)
      sendAcknowledgement(sessionId, { task_key: entry.slice(0, at), marker: entry.slice(at + 1) });
  }
}

export function useAcknowledgements(sessionId: string): (key: string, marker: string) => boolean {
  const list = useStore(acknowledgements);
  const accountVersion = useSyncExternalStore(
    (listener) => {
      accountListeners.add(listener);
      return (): void => {
        accountListeners.delete(listener);
      };
    },
    () => accountAcknowledgementsVersion,
    () => 0,
  );
  const [expiry, setExpiry] = useState(0);
  useEffect(() => {
    const entries = [...list, ...(accountAcknowledgements.get(sessionId) ?? [])];
    if (!entries.some((entry) => entry.includes("@offline:") || entry.includes("@blocker:")))
      return;
    const timer = setInterval(() => setExpiry((value) => value + 1), 60_000);
    return () => clearInterval(timer);
  }, [list, accountVersion, sessionId]);
  return useMemo(() => {
    const now = Date.now();
    // Expiry ticks invalidate the projection even if no server update arrived.
    void expiry;
    const local = new Set(list);
    const account = accountAcknowledgements.get(sessionId);
    return (key: string, marker: string): boolean => {
      const entry = entryOf(key, marker);
      if (marker.startsWith("offline:") || marker.startsWith("blocker:")) {
        const prefix = entry + ":";
        const valid = (candidate: string) =>
          candidate.startsWith(prefix) &&
          now - Number(candidate.slice(prefix.length)) < 30 * 60_000;
        return [
          ...(account ?? []),
          ...list
            .filter((value) => value.startsWith(sessionId + "\n"))
            .map((value) => value.slice(sessionId.length + 1)),
        ].some(valid);
      }
      return (
        local.has(sessionEntryOf(sessionId, entry)) ||
        local.has(entry) ||
        (account?.has(entry) ?? false)
      );
    };
  }, [list, accountVersion, sessionId, expiry]);
}

/** Whether this device acknowledged a task in this session. */
export function acknowledgedInSession(sessionId: string, key: string, marker: string): boolean {
  const entry = sessionEntryOf(sessionId, entryOf(key, marker));
  if (marker.startsWith("blocker:") || marker.startsWith("offline:")) {
    return acknowledgements.get().some(candidate => candidate.startsWith(entry + ":") && Date.now() - Number(candidate.slice(entry.length + 1)) < 30 * 60_000);
  }
  return acknowledgements.get().includes(entry);
}

export function canAcknowledge(task: TaskSummary): boolean {
  return (
    failureNeedsAttention(task) ||
    (task.attention === "needs_you" && task.watch?.attention === "offline")
  );
}

export function ackKey(task: TaskSummary): string {
  return task.watch ? "watch:" + task.watch.target : task.key;
}

export function failureAckMarker(task: Pick<TaskSummary, "call" | "unified">): string {
  if (callHumanBlocker(task.call))
    return "blocker:" + (task.call?.finished_at_ms ?? task.call?.updated_at_ms) + ":" + task.call?.error?.code;
  const revision = task.unified?.ended_at_ms ?? task.unified?.updated_at_ms ?? task.call?.finished_at_ms ?? task.call?.updated_at_ms;
  return revision === undefined ? "" : "blocker:" + revision + ":undeliverable";
}

export function ackMarker(task: TaskSummary): string {
  return task.watch
    ? "offline:" + (task.watch.attentionSince ?? task.watch.startedAt)
    : failureRequiresHuman(task)
      ? failureAckMarker(task)
      : task.unified
        ? String(task.unified.ended_at_ms ?? task.unified.updated_at_ms)
        : task.subagent
          ? subagentMarker(task.subagent)
          : task.call
            ? String(task.call.finished_at_ms ?? task.call.updated_at_ms)
            : "";
}

/** Acknowledge an actor-required failure or offline blocker, never a pending input. */
export function acknowledgeTask(sessionId: string, task: TaskSummary): void {
  if (!canAcknowledge(task)) return;
  const base = ackMarker(task);
  if (!base) return;
  const marker = base.startsWith("offline:") || base.startsWith("blocker:") ? base + ":" + Date.now() : base;
  const key = ackKey(task);
  const entry = sessionEntryOf(sessionId, entryOf(key, marker));
  const current = acknowledgements.get();
  if (!current.includes(entry)) acknowledgements.set([...current, entry]);
  sendAcknowledgement(sessionId, { task_key: key, marker });
}
