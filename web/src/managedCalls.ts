import { jsonValueEqual } from "./sessionIdentity";
import { apiFetch, apiFetchJson, apiFetchStatus } from "./api/httpClient";
import { isContextClear } from "./contextBoundaries";
import { compactModelDisplayLabel } from "./modelPresentation";
import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import type { SessionMeta } from "./protocol";
import { providerDisplayName, useProviderLabels } from "./providerDisplayName";
import { useStoreSelector } from "./store";

/** A parent-scoped managed call summary. Execution state, a structured review
 * result and the calling workflow's disposition of findings are separate
 * facts; only the first two come from Matrix. */
export type ManagedCallState =
  | "queued"
  | "starting"
  | "running"
  | "waiting_input"
  | "stopping"
  | "completed"
  | "failed"
  | "cancelled";

/** Why an active call does not work yet: an identical earlier review will
 * answer it, or its prompt waits for the end of a quota limit. */
export type CallWait =
  | { kind: "call"; call_id: string }
  | { kind: "quota"; quota_group: string | null; until_ms: number };

export interface CallUsage {
  total_tokens: number;
  input_tokens: number;
  output_tokens: number;
  cached_input_tokens: number | null;
  uncached_input_tokens: number | null;
  cache_write_tokens: number | null;
  reasoning_tokens: number | null;
}

export interface ManagedCallSummary {
  call_id: string;
  request_id: string;
  provider: string;
  /** Observed child's immutable binding; absent historical evidence stays unknown. */
  provider_account_id?: string | null;
  purpose: string;
  labels: Record<string, string>;
  placement: {
    parent_session_id: string;
    machine_id: string;
    workspace_id: string;
  };
  child_session_id: string;
  state: ManagedCallState;
  created_at_ms: number;
  updated_at_ms: number;
  started_at_ms?: number | null;
  finished_at_ms?: number | null;
  configuration?: Record<string, string> | null;
  preset?: string | null;
  selection?: string | null;
  input_revision: string | null;
  has_result: boolean;
  notice_delivery?: { state: string; reason?: string };
  waiting_for?: CallWait;
  /** The agent may not have received the result, and no person has written since. */
  result_may_be_missing?: boolean;
  usage?: CallUsage | null;
  reused_from?: string | null;
  reused_child_session_id?: string | null;
  runtime_machine_id: string | null;
  provider_version: string | null;
  cancel_requested: boolean;
  error: { code: string; detail?: string } | null;
  verdict?: string;
  finding_count?: number;
}

export interface ManagedCallResult {
  text?: string;
  truncated?: boolean;
  structured?: unknown;
  stop_reason?: string;
  usage?: CallUsage | null;
  reused_from?: {
    call_id: string;
    child_session_id: string;
    started_at_ms: number | null;
    finished_at_ms: number | null;
  };
  review_input?: { root: string; base: string; task: string };
}

export interface ManagedCallDetail extends
  Omit<
    ManagedCallSummary,
    "verdict" | "finding_count" | "has_result" | "cancel_requested"
  > {
  result: ManagedCallResult | null;
  cancel_requested_at_ms?: number | null;
  provider_generation_digest?: string | null;
  /** The requested files' blobs in the reviewed snapshot; absent before
   *  the Machine records them. */
  input_files?: readonly { readonly path: string; readonly blob: string }[];
}

const ACTIVE: ReadonlySet<ManagedCallState> = new Set([
  "queued",
  "starting",
  "running",
  "waiting_input",
  "stopping",
]);

export function callActive(state: ManagedCallState): boolean {
  return ACTIVE.has(state);
}

function object(value: unknown): Record<string, unknown> | null {
  return value !== null && typeof value === "object" && !Array.isArray(value)
    ? value as Record<string, unknown>
    : null;
}

/**
 * The parent of a managed child conversation, read from its binding: a
 * target-local child's own record, or the `managed` constraint of a child
 * whose Agent runtime is on another Machine.
 */
export function managedChildParent(
  session: SessionMeta | undefined,
): string | null {
  const binding = object(session?.execution_binding);
  if (binding?.schema !== 1) return null;
  if (binding.phase === "managed_child") {
    return typeof binding.parent_session_id === "string"
      ? binding.parent_session_id
      : null;
  }
  const managed = object(binding.managed);
  return typeof managed?.parent_session_id === "string"
    ? managed.parent_session_id
    : null;
}

export function isManagedChild(session: SessionMeta | undefined): boolean {
  return managedChildParent(session) !== null;
}

export function callStateLabel(
  call: Pick<ManagedCallSummary, "state" | "cancel_requested" | "reused_from" | "waiting_for">,
): string {
  if (call.waiting_for && !call.cancel_requested) return "Waiting";
  if (call.state === "completed" && call.reused_from) return "Reused";
  switch (call.state) {
    case "queued":
      return call.cancel_requested ? "Stopping" : "Queued";
    case "starting":
      return "Starting";
    case "running":
      return call.cancel_requested ? "Stopping" : "Running";
    case "waiting_input":
      return "Needs input";
    case "stopping":
      return "Stopping";
    case "completed":
      return "Done";
    case "failed":
      return "Failed";
    case "cancelled":
      return "Cancelled";
  }
}

/** What the call waits for, in words; null while it does not wait. */
export function callWaitText(
  call: Pick<ManagedCallSummary, "waiting_for">,
  nowMs: number = Date.now(),
): string | null {
  const wait = call.waiting_for;
  if (!wait) return null;
  if (wait.kind === "call") return `Waiting for the result of call ${wait.call_id}`;
  const quota = wait.quota_group ? `the ${wait.quota_group.replaceAll("_", "/")} quota` : "the quota";
  return `Waiting for ${quota} until ${startedLabel(wait.until_ms, nowMs)}`;
}

export type CallTone = "active" | "success" | "error" | "neutral";

export function callConversationId(
  call: Pick<ManagedCallSummary, "child_session_id" | "reused_child_session_id">,
): string {
  return call.reused_child_session_id ?? call.child_session_id;
}

export function callTone(state: ManagedCallState): CallTone {
  if (callActive(state)) return "active";
  if (state === "completed") return "success";
  if (state === "failed") return "error";
  return "neutral";
}

/** Labels are caller-owned display metadata; never authority or workflow. */
export function callTitle(
  call: Pick<ManagedCallSummary, "labels" | "purpose" | "request_id">,
): string {
  const aspect = call.labels["aspect"];
  const round = call.labels["round"];
  const parts = [
    aspect ? aspect.replace(/[-_]/g, " ") : null,
    round ? `round ${round}` : null,
  ].filter((value): value is string => value !== null);
  if (parts.length > 0) return parts.join(" · ");
  return call.labels["title"] ?? call.purpose.replace(/_/g, " ");
}

/** Persisted observations, never today's mutable Provider catalog. */
export function callModelLabel(call: Pick<ManagedCallSummary, "configuration" | "preset">): string {
  const model = call.configuration?.model;
  const effort = call.configuration?.reasoning_effort ?? call.configuration?.effort;
  if (model) return [compactModelDisplayLabel(model), effort].filter(Boolean).join(" · ");
  return call.preset ? `Selected: ${call.preset}` : "Model not recorded";
}

/** Only the call's recorded values describe its execution, including failed
 * starts. Never fill historical gaps from a mutable Provider preset. */
export function callExecutionParameters(call: Pick<ManagedCallSummary, "configuration" | "preset">): { label: string; value: string }[] {
  const config = call.configuration;
  const permission = ["permission_mode", "sandbox_mode", "approval_policy"]
    .flatMap((key) => config?.[key] ? [`${key}: ${config[key]}`] : []);
  return [
    { label: "Model", value: config?.model || "Not recorded" },
    { label: "Reasoning", value: config?.reasoning_effort || config?.effort || "Not recorded" },
    { label: "Permission", value: permission.join(" · ") || "Not recorded" },
    ...(config?.session_mode || config?.mode ? [{ label: "Mode", value: config.session_mode || config.mode! }] : []),
    ...(call.preset ? [{ label: "Preset", value: call.preset }] : []),
  ];
}

/** Compact titles omit transport IDs, but repeated tasks still need identity.
 * Number by creation order, never status or the incoming poll order. */
export function callPreviewTitles(calls: readonly ManagedCallSummary[]): Map<string, string> {
  const titles = new Map<string, string>();
  const groups = new Map<string, ManagedCallSummary[]>();
  for (const call of calls) {
    const title = (call.labels["title"]?.trim() || call.labels["aspect"]?.trim() || call.purpose)
      .replace(/[-_]/g, " ");
    titles.set(call.call_id, title);
    const key = title.toLocaleLowerCase();
    const group = groups.get(key) ?? [];
    group.push(call);
    groups.set(key, group);
  }
  for (const group of groups.values()) {
    if (group.length < 2) continue;
    group.sort((a, b) => a.created_at_ms - b.created_at_ms || a.call_id.localeCompare(b.call_id));
    group.forEach((call, index) => titles.set(call.call_id, `${titles.get(call.call_id)} · ${index + 1}`));
  }
  return titles;
}

export function callGroup(
  call: Pick<ManagedCallSummary, "labels">,
): string | null {
  return call.labels["group"] ?? call.labels["task"] ?? call.labels["review_task"] ?? null;
}

/** Report native evidence; a missing counter is never zero or a cost estimate. */
export function callUsageRows(
  usage: CallUsage | null | undefined,
  reusedFrom?: string | null,
): { label: string; value: string }[] {
  if (reusedFrom) {
    return [{ label: "Usage", value: "Reused result; no new model request" }];
  }
  if (!usage) {
    return [{
      label: "Usage",
      value: "Not reported by this worker / provider",
    }];
  }
  const count = (value: number | null): string =>
    value == null ? "Not reported" : value.toLocaleString();
  return [
    { label: "New input tokens", value: count(usage.uncached_input_tokens) },
    { label: "Cached input tokens", value: count(usage.cached_input_tokens) },
    { label: "Output tokens", value: count(usage.output_tokens) },
    { label: "Total tokens", value: count(usage.total_tokens) },
    {
      label: "Reasoning (included in output)",
      value: count(usage.reasoning_tokens),
    },
  ];
}

export function machineName(id: string | null | undefined): string {
  if (!id) return "Unknown";
  return id.toLowerCase() === "ovh"
    ? "OVH"
    : id.charAt(0).toUpperCase() + id.slice(1);
}

/** Claude and Codex keep their short names; any other Provider is named by its
 * signed Plugin (for example Antigravity), else by its id. */
export function providerLabel(provider: string): string {
  return provider === "claude-code"
    ? "Claude"
    : provider === "codex"
    ? "Codex"
    : providerDisplayName(provider) ?? provider;
}

export function elapsedLabel(fromMs: number, toMs: number): string {
  const seconds = Math.max(0, Math.round((toMs - fromMs) / 1000));
  if (seconds < 60) return `${seconds}s`;
  const minutes = Math.floor(seconds / 60);
  if (minutes < 60) return `${minutes}m ${seconds % 60}s`;
  return `${Math.floor(minutes / 60)}h ${minutes % 60}m`;
}

/** Keep preview and detail ages current without updating hidden views. */
export function useCallClock(): number {
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    const update = (): void => {
      if (document.visibilityState !== "hidden") setNow(Date.now());
    };
    const timer = globalThis.setInterval(update, 30_000);
    document.addEventListener("visibilitychange", update);
    return () => {
      globalThis.clearInterval(timer);
      document.removeEventListener("visibilitychange", update);
    };
  }, []);
  return now;
}

/** Shared compact relative start time for call previews and detail headers. */
export function callAgeLabel(atMs: number, nowMs: number): string {
  const minutes = Math.max(0, Math.floor((nowMs - atMs) / 60_000));
  if (minutes < 1) return "now";
  const days = Math.floor(minutes / 1440);
  const hours = Math.floor(minutes / 60) % 24;
  const remainingMinutes = minutes % 60;
  const parts = [
    days ? `${days}d` : "",
    hours ? `${hours}h` : "",
    !days && remainingMinutes ? `${remainingMinutes}m` : "",
  ].filter(Boolean);
  return `${parts.join(" ")} ago`;
}

/** When a call started, as compactly as it stays unambiguous: the time
 * today, "Yesterday" or the date before that, and the year only when it
 * differs. Paired with its duration, it also places the call's end. */
export function startedLabel(atMs: number, nowMs: number = Date.now()): string {
  const at = new Date(atMs);
  const now = new Date(nowMs);
  const time = at.toLocaleTimeString("en-GB", {
    hour: "2-digit",
    minute: "2-digit",
  });
  const day = (date: Date) =>
    new Date(date.getFullYear(), date.getMonth(), date.getDate()).getTime();
  const days = Math.round((day(now) - day(at)) / 86_400_000);
  if (days === 0) return time;
  if (days === 1) return `Yesterday ${time}`;
  const date = at.toLocaleDateString("en-US", {
    month: "short",
    day: "numeric",
    ...(at.getFullYear() === now.getFullYear() ? {} : { year: "numeric" }),
  });
  return `${date} ${time}`;
}

/** Exact start and end for a hover or long-press title. */
export function callTimesTitle(
  call: Pick<ManagedCallSummary, "created_at_ms" | "started_at_ms" | "finished_at_ms" | "state">,
): string {
  const created = `Created ${new Date(call.created_at_ms).toLocaleString()}`;
  const started = call.started_at_ms == null ? "Start not recorded" : `Started ${new Date(call.started_at_ms).toLocaleString()}`;
  const finished = call.finished_at_ms == null ? (callActive(call.state) ? "In progress" : "Finish not recorded") : `Finished ${new Date(call.finished_at_ms).toLocaleString()}`;
  return `${created} · ${started} · ${finished}`;
}

export function shortRevision(revision: string | null | undefined): string {
  if (!revision) return "—";
  return revision.replace(/^sha256:/, "").slice(0, 12);
}

export interface CallsOverview {
  total: number;
  active: number;
  completed: number;
  failed: number;
  activeTitle: string | null;
  findings: number;
}

export function callsOverview(
  calls: readonly ManagedCallSummary[],
): CallsOverview {
  const active = calls.filter((call) => callActive(call.state));
  return {
    total: calls.length,
    active: active.length,
    completed: calls.filter((call) => call.state === "completed").length,
    failed: calls.filter((call) => call.state === "failed").length,
    activeTitle: active[0] ? callTitle(active[0]) : null,
    findings: calls.reduce((sum, call) => sum + (call.finding_count ?? 0), 0),
  };
}

/** Findings from a structured review result, when the caller's schema used
 * the common `findings` shape. Anything else is shown as raw JSON. */
export interface ReviewFinding {
  title: string;
  body: string | null;
  severity: string | null;
  location: string | null;
}

export function reviewFindings(structured: unknown): ReviewFinding[] | null {
  const root = object(structured);
  if (!root || !Array.isArray(root.findings)) return null;
  return root.findings.map((value) => {
    const finding = object(value) ?? {};
    const text = (key: string): string | null =>
      typeof finding[key] === "string" ? finding[key] as string : null;
    const file = text("file") ?? text("path");
    const line = typeof finding.line_start === "number"
      ? finding.line_start
      : typeof finding.line === "number"
      ? finding.line
      : null;
    return {
      title: text("title") ?? text("summary") ?? "Finding",
      body: text("body") ?? text("details") ?? text("recommendation"),
      severity: text("severity") ?? text("priority"),
      location: file ? (line !== null ? `${file}:${line}` : file) : null,
    };
  });
}

export function reviewSummary(structured: unknown): string | null {
  const root = object(structured);
  return root && typeof root.summary === "string" ? root.summary : null;
}

export function reviewVerdict(structured: unknown): string | null {
  const root = object(structured);
  return root && typeof root.verdict === "string" ? root.verdict : null;
}

export async function fetchCalls(
  parent: string,
  signal?: AbortSignal,
): Promise<ManagedCallSummary[]> {
  const response = await apiFetch(
    `/api/sessions/${encodeURIComponent(parent)}/calls`,
    { expectedStatuses: [404], signal: signal ?? null },
  );
  if (response.status === 404) return [];
  if (!response.ok) throw new Error(`Calls unavailable (${response.status})`);
  const body = await apiFetchJson(response) as { calls?: ManagedCallSummary[] };
  return Array.isArray(body.calls) ? body.calls : [];
}

/** `/calls` returns this many newest records; a full page may omit older ones. */
export const CALLS_PAGE = 100;

/** One Call outside the listed page: `null` only on authoritative evidence that
 *  its row should go (dismissed, or no longer in the ledger). */
export function projectCallSummaryFromDetail(
  raw: ManagedCallDetail & Partial<ManagedCallSummary>,
): ManagedCallSummary {
  const structured = object(raw.result?.structured);
  const verdict = raw.verdict ?? (typeof structured?.verdict === "string" ? structured.verdict : undefined);
  const findingCount = raw.finding_count ??
    (Array.isArray(structured?.findings) ? structured.findings.length : undefined);
  const reusedFrom = raw.reused_from ?? raw.result?.reused_from?.call_id ?? null;
  const reusedChild = raw.reused_child_session_id ?? raw.result?.reused_from?.child_session_id ?? null;
  const {
    events: _events,
    request: _request,
    prompt_excerpt: _promptExcerpt,
    result: _result,
    ...summaryFields
  } = raw as ManagedCallDetail & Partial<ManagedCallSummary> & {
    events?: unknown;
    request?: unknown;
    prompt_excerpt?: unknown;
  };
  return {
    ...summaryFields,
    has_result: Boolean(raw.has_result || raw.result != null),
    cancel_requested: Boolean(raw.cancel_requested || raw.cancel_requested_at_ms != null),
    reused_from: reusedFrom,
    reused_child_session_id: reusedChild,
    usage: raw.usage ?? raw.result?.usage ?? null,
    ...(verdict === undefined ? {} : { verdict }),
    ...(findingCount === undefined ? {} : { finding_count: findingCount }),
  };
}

export async function fetchAnchoredCall(
  parent: string,
  call: string,
): Promise<ManagedCallSummary | null> {
  const response = await apiFetch(
    `/api/sessions/${encodeURIComponent(parent)}/calls/${encodeURIComponent(call)}`,
    { expectedStatuses: [404] },
  );
  if (response.status === 404) return null;
  if (!response.ok) throw new Error(`Call unavailable (${String(response.status)})`);
  const body = await apiFetchJson(response) as {
    call: ManagedCallDetail & Partial<ManagedCallSummary>;
    dismissed?: boolean;
  };
  if (body.dismissed === true) return null;
  return projectCallSummaryFromDetail(body.call);
}

export async function fetchCall(
  parent: string,
  call: string,
  signal?: AbortSignal,
): Promise<ManagedCallDetail> {
  const response = await apiFetch(
    `/api/sessions/${encodeURIComponent(parent)}/calls/${
      encodeURIComponent(call)
    }`,
    { signal: signal ?? null },
  );
  if (!response.ok) throw new Error(`Call unavailable (${response.status})`);
  const body = await apiFetchJson(response) as { call: ManagedCallDetail };
  return body.call;
}

export async function cancelCall(parent: string, call: string): Promise<void> {
  const response = await apiFetchStatus(
    `/api/sessions/${encodeURIComponent(parent)}/calls/${
      encodeURIComponent(call)
    }/cancel`,
    { method: "POST" },
  );
  if (!response.ok) {
    throw new Error(`Stop was not recorded (${response.status})`);
  }
}

export async function dismissCalls(parent: string, ids: string[], dismissed = true): Promise<string[]> {
  const response = await apiFetch(`/api/sessions/${encodeURIComponent(parent)}/calls/dismiss`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ call_ids: ids, dismissed }),
  });
  if (!response.ok) throw new Error(`Calls could not be cleared (${response.status}); retry safely`);
  const result = await apiFetchJson(response) as { call_ids: string[] };
  return result.call_ids;
}

interface CallsSnapshot {
  calls: ManagedCallSummary[];
  observedAt: number | null;
  error: string | null;
}

interface CallsFeed {
  snapshot: CallsSnapshot;
  listeners: Set<() => void>;
  controller: AbortController | null;
  timer: ReturnType<typeof setTimeout> | undefined;
  active: boolean;
}

const EMPTY_CALLS: CallsSnapshot = { calls: [], observedAt: null, error: null };
// One poll per parent, shared by every surface that shows its calls (the
// background-tasks bar, transcript anchors, the inspector, the legacy dock).
const callFeeds = new Map<string, CallsFeed>();

/** Read the latest cached call summary for synchronous stop revalidation. */
export function cachedCallSummary(parent: string, callId: string): ManagedCallSummary | null {
  return callFeeds.get(parent)?.snapshot.calls.find((c) => c.call_id === callId) ?? null;
}

// Older anchored calls can still change outside an unchanged first page.
// Let those readers retry without invalidating every React subscriber.
const unchangedPolls = new Set<(parent: string, at: number) => void>();
export function onUnchangedCalls(listener: (parent: string, at: number) => void): () => void {
  unchangedPolls.add(listener);
  return () => { unchangedPolls.delete(listener); };
}

function publishFeed(feed: CallsFeed, next: Partial<CallsSnapshot>): void {
  const previous = feed.snapshot;
  if (next.error === previous.error && (!next.calls ||
    (previous.observedAt !== null && jsonValueEqual(previous.calls, next.calls)))) return;
  feed.snapshot = { ...previous, ...next };
  for (const listener of feed.listeners) listener();
}

function loadFeed(parent: string, feed: CallsFeed): void {
  if (feed.timer !== undefined) globalThis.clearTimeout(feed.timer);
  feed.timer = undefined;
  feed.controller?.abort();
  if (feed.listeners.size === 0) return;
  if (typeof document !== "undefined" && document.visibilityState === "hidden") {
    feed.timer = globalThis.setTimeout(() => loadFeed(parent, feed), 5_000);
    return;
  }
  const controller = new AbortController();
  feed.controller = controller;
  void fetchCalls(parent, controller.signal).then((next) => {
    if (controller.signal.aborted) return;
    feed.active = next.some((call) => callActive(call.state));
    const previous = feed.snapshot;
    const at = Date.now();
    publishFeed(feed, { calls: next, observedAt: at, error: null });
    if (previous === feed.snapshot) {
      for (const notify of unchangedPolls) notify(parent, at);
    }
  }).catch((reason: unknown) => {
    if (!controller.signal.aborted) {
      publishFeed(feed, {
        error: reason instanceof Error ? reason.message : "Calls unavailable",
      });
    }
  }).finally(() => {
    if (!controller.signal.aborted && callFeeds.get(parent) === feed) {
      feed.controller = null;
      feed.timer = globalThis.setTimeout(
        () => loadFeed(parent, feed),
        feed.active ? 2_000 : 20_000,
      );
    }
  });
}

function subscribeCalls(parent: string, listener: () => void): () => void {
  let feed = callFeeds.get(parent);
  if (!feed) {
    feed = {
      snapshot: EMPTY_CALLS,
      listeners: new Set(),
      controller: null,
      timer: undefined,
      active: false,
    };
    callFeeds.set(parent, feed);
  }
  const owned = feed;
  owned.listeners.add(listener);
  if (owned.listeners.size === 1) loadFeed(parent, owned);
  return (): void => {
    owned.listeners.delete(listener);
    if (owned.listeners.size > 0) return;
    owned.controller?.abort();
    if (owned.timer !== undefined) globalThis.clearTimeout(owned.timer);
    if (callFeeds.get(parent) === owned) callFeeds.delete(parent);
  };
}

/** Read the parent's calls again now (after a Stop, Clear or Undo). */
export function refreshCalls(parent: string): void {
  const feed = callFeeds.get(parent);
  if (feed) loadFeed(parent, feed);
}

/** Poll one parent's calls. Active calls refresh quickly; settled lists slowly.
 * The last observation is kept across network failures with its age. Every
 * consumer of one parent shares a single poll. Without `awaitsFirstAnswer` a
 * first answer of no calls is what the caller already shows, not an update. */
export function useManagedCalls(parent: string | null, awaitsFirstAnswer = true): {
  calls: ManagedCallSummary[];
  observedAt: number | null;
  error: string | null;
  refresh: () => void;
} {
  // The labels this list shows read the Provider Catalog cache.
  useProviderLabels();
  const clearedAt = useStoreSelector((snapshot) => {
    const timeline = parent ? snapshot.timelines.get(parent) : undefined;
    for (let index = (timeline?.length ?? 0) - 1; index >= 0; index -= 1) {
      const event = timeline?.[index];
      if (event?.kind === "update" && isContextClear(event.update.sessionUpdate)) {
        return typeof event.update.at === "number" ? event.update.at : 0;
      }
    }
    return 0;
  });
  const subscribe = useCallback(
    (listener: () => void) => parent ? subscribeCalls(parent, listener) : () => undefined,
    [parent],
  );
  const snapshot = useSyncExternalStore(
    subscribe,
    () => {
      const next = (parent ? callFeeds.get(parent)?.snapshot : undefined) ?? EMPTY_CALLS;
      return awaitsFirstAnswer || next.calls.length > 0 || next.error !== null ? next : EMPTY_CALLS;
    },
    () => EMPTY_CALLS,
  );
  const clearedRef = useRef(clearedAt);
  useEffect(() => {
    if (clearedRef.current === clearedAt) return;
    clearedRef.current = clearedAt;
    if (parent) refreshCalls(parent);
  }, [parent, clearedAt]);
  const { calls, observedAt, error } = snapshot;
  return {
    // Clear is visible before the durable writer and an older HTTP poll settle.
    // Neither a stale response nor a finishing old child may repaint this rail.
    calls: useMemo(
      () => clearedAt ? calls.filter((call) => call.created_at_ms >= clearedAt) : calls,
      [calls, clearedAt],
    ),
    observedAt,
    error,
    refresh: useCallback((): void => {
      if (parent) refreshCalls(parent);
    }, [parent]),
  };
}

export function useManagedCall(
  parent: string | null,
  call: string | null,
  revision: number,
): {
  detail: ManagedCallDetail | null;
  error: string | null;
} {
  useProviderLabels();
  const [detail, setDetail] = useState<ManagedCallDetail | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    setDetail(null);
    setError(null);
  }, [parent, call]);
  useEffect(() => {
    if (!parent || !call) return;
    const controller = new AbortController();
    void fetchCall(parent, call, controller.signal).then((value) => {
      setDetail(value);
      setError(null);
    }).catch((reason: unknown) => {
      if (!controller.signal.aborted) {
        setError(reason instanceof Error ? reason.message : "Call unavailable");
      }
    });
    return (): void => controller.abort();
  }, [parent, call, revision]);
  return { detail, error };
}

const meta = import.meta;
if (import.meta.env?.NODE_ENV === "test" && "require" in meta && typeof meta.require === "function") {
  const { test } = meta.require("bun:test");
  const { assertEquals } = meta.require("../../tools/test-assert.ts");
  test("[ci-count] unchanged call polls preserve the snapshot without notifying subscribers", () => {
    let emissions = 0;
    const feed: CallsFeed = {
      snapshot: EMPTY_CALLS, listeners: new Set([() => { emissions++; }]),
      controller: null, timer: undefined, active: false,
    };
    const calls = [{ call_id: "a", state: "running" }] as ManagedCallSummary[];
    publishFeed(feed, { calls, observedAt: 1, error: null });
    const first = feed.snapshot;
    publishFeed(feed, { calls: structuredClone(calls), observedAt: 2, error: null });
    assertEquals([emissions, feed.snapshot === first], [1, true]);
    publishFeed(feed, { calls: [], observedAt: 3, error: null });
    assertEquals(emissions, 2);
  });
}
