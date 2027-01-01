import type { TaskRow } from "./api/sessionTasks";
// View-model summaries and device-local presentation state for background tasks.
// Must not import store.ts: the store feeds it.

import {
  ackKey,
  ackMarker,
  failureAckMarker,
  failureRequiresHuman,
  failureNeedsAttention,
} from "./backgroundTaskAcknowledgements";
import type { PeerWatch } from "./api/peerWatchesApi";
import type { ConfigOption, SessionMeta } from "./protocol";
import type { CallApproval } from "./callApproval";
import { callApprovalTitle } from "./callApproval";
import type { PendingPermission, RenderItem } from "./derive";
import {
  callActive,
  callModelLabel,
  callStateLabel,
  callTitle,
  elapsedLabel,
  type ManagedCallSummary,
  providerLabel,
} from "./managedCalls";
import {
  type DisplayGroup,
  type Subagent,
  subagentCounts,
  subagentStatus,
  terminalGroup,
} from "./subagents";
import { activeRunConfigPreset, runConfigPresets } from "./runConfigPresets";
import { type ReconciledBy } from "./backgroundTaskAuthority";
import { contextStaleAfterCompaction } from "./contextUsageRecord";

export type TaskSource = "subagent" | "call" | "approval" | "observed" | "watch";

export interface TaskDiagnostics {
  source: TaskSource;
  entity: string;
  execution: string | null;
  incarnation: string | null;
  sourceRevision: string | null;
  observedSeq: number | null;
  anchorSeq: number | null;
  reconciledBy: ReconciledBy | null;
  reconciledAt: number | null;
}

export interface TaskSummary {
  /** Source-prefixed task identity. */
  key: string;
  source: TaskSource;
  title: string;
  subtitle: string;
  group: DisplayGroup;
  /** Always shown; the terminal text once terminal. */
  chip: string;
  attention: "none" | "needs_you" | "failed_unseen";
  parentKey: string | null;
  /** Needs-you and unseen failures among descendants. */
  childAttention: number;
  /** Direct children, for the `(+N)` count. */
  childCount: number;
  /** A current Stop grant. */
  canStop: boolean;
  anchorSeq: number | null;
  /** Observation health beside the execution state (R3), e.g. "Reconnecting". */
  health: string | null;
  /** Pending requests this client can answer (R4). */
  pendingRequests: number;
  /** Ordering within a group: newest first. */
  sortAt: number;
  diag: TaskDiagnostics;
  subagent?: Subagent;
  call?: ManagedCallSummary;
  approval?: CallApproval;
  unified?: TaskRow;
  acknowledgedBlocker?: boolean;
  watch?: {
    target: string;
    provider: string;
    providerVersion: string | undefined;
    providerDigest: string | undefined;
    startedAt: number;
    attention?: PeerWatch["attention"];
    attentionSince?: number | undefined;
    taskId?: string | null | undefined;
    model?: string | null | undefined;
    reasoning?: string | null | undefined;
    preset?: string | null | undefined;
    state?: PeerWatch["state"];
    machine?: string | undefined;
    executionMachine?: string | undefined;
    contextPercent?: number | undefined;
  };
}

export function subagentKey(child: string): string {
  return `subagent:${child}`;
}

export function callKey(callId: string): string {
  return `call:${callId}`;
}

export interface SubagentSummaryContext {
  pendingRequests?: number;
  stopping?: boolean;
  anchorSeq?: number | null;
  reconciledBy?: ReconciledBy | null;
  reconciledAt?: number | null;
  acknowledged?: (key: string, marker: string) => boolean;
}

export function subagentSummary(
  subagent: Subagent,
  context: SubagentSummaryContext = {},
): TaskSummary {
  const key = subagentKey(subagent.id);
  const pendingRequests = context.pendingRequests ?? 0;
  const status = subagent.unavailable
    ? { label: "No longer available", group: "unavailable" as const }
    : subagentStatus(subagent, {
        pendingRequests,
        ...(context.stopping === undefined ? {} : { stopping: context.stopping }),
      });
  return {
    key,
    source: "subagent",
    title: subagent.title,
    subtitle: [subagent.description, subagentCounts(subagent)].filter(Boolean).join(" · "),
    group: status.group,
    chip: status.label,
    attention: status.group === "needs_you" ? "needs_you" : "none",
    parentKey: subagent.parentId ? subagentKey(subagent.parentId) : null,
    childAttention: 0,
    childCount: 0,
    canStop:
      subagent.cancellable &&
      !subagent.unavailable &&
      (status.group === "active" || status.group === "waiting" || status.group === "needs_you"),
    anchorSeq: context.anchorSeq ?? null,
    health: null,
    pendingRequests,
    sortAt: subagent.observedSeq ?? subagent.revision,
    diag: {
      source: "subagent",
      entity: subagent.id,
      execution: null,
      incarnation: subagent.incarnation,
      sourceRevision: String(subagent.revision),
      observedSeq: subagent.observedSeq,
      anchorSeq: context.anchorSeq ?? null,
      reconciledBy: context.reconciledBy ?? null,
      reconciledAt: context.reconciledAt ?? null,
    },
    subagent,
  };
}

export interface CallSummaryContext {
  anchorSeq?: number | null;
  /** The call's execution Machine is not connected now. */
  machineUnreachable?: boolean;
  /** The last ledger read failed; the shown state is the last observation. */
  stale?: boolean;
  acknowledged?: (key: string, marker: string) => boolean;
  now?: number;
}

function callGroupOf(call: ManagedCallSummary): DisplayGroup {
  switch (call.state) {
    case "queued":
    case "starting":
    case "running":
      return "active";
    case "waiting_input":
      return "needs_you";
    case "stopping":
      return "stopping";
    case "completed":
      return "done";
    case "failed":
      return "failed";
    case "cancelled":
      return "stopped";
  }
}

function callChip(call: ManagedCallSummary): string {
  switch (call.state) {
    case "queued":
      return "Queued";
    case "starting":
      return "Starting";
    case "running":
      return "Working";
    case "waiting_input":
      return "Waiting";
    case "stopping":
      return "Stopping";
    case "completed":
      return "Done";
    case "failed":
      return call.error?.code ? `Failed: ${call.error.code.replaceAll("_", " ")}` : "Failed";
    case "cancelled":
      return "Stopped";
  }
}

export function callSummary(
  call: ManagedCallSummary,
  context: CallSummaryContext = {},
): TaskSummary {
  const key = callKey(call.call_id);
  const group = callGroupOf(call);
  const now = context.now ?? Date.now();
  const active = callActive(call.state);
  const model = callModelLabel(call);
  const elapsed =
    call.finished_at_ms && (call.started_at_ms ?? call.created_at_ms)
      ? elapsedLabel(call.started_at_ms ?? call.created_at_ms, call.finished_at_ms)
      : active
        ? elapsedLabel(call.started_at_ms ?? call.created_at_ms, now)
        : "";
  const failedUnseen =
    !active &&
    failureRequiresHuman({ call }) &&
    !(
      context.acknowledged?.(
        key,
        failureAckMarker({ call }),
      ) ?? false
    );
  return {
    key,
    source: "call",
    title: callTitle(call),
    subtitle: [providerLabel(call.provider), model, elapsed].filter(Boolean).join(" · "),
    group,
    chip: callChip(call),
    attention: group === "needs_you" ? "needs_you" : failedUnseen ? "failed_unseen" : "none",
    parentKey: null,
    childAttention: 0,
    childCount: 0,
    canStop: active && !call.cancel_requested && call.state !== "stopping",
    anchorSeq: context.anchorSeq ?? null,
    // R3: the ledger state is kept while its Machine is unreachable.
    health: active && (context.machineUnreachable || context.stale) ? "Reconnecting" : null,
    pendingRequests: 0,
    sortAt: call.created_at_ms,
    diag: {
      source: "call",
      entity: call.child_session_id,
      execution: call.call_id,
      incarnation: null,
      sourceRevision: callStateLabel(call),
      observedSeq: null,
      anchorSeq: context.anchorSeq ?? null,
      reconciledBy: null,
      reconciledAt: null,
    },
    call,
  };
}

/** A pending admission is its own attention item, not a Call (§5). */
export function approvalSummary(approval: CallApproval): TaskSummary {
  const id = approval.request_ids?.join(",") ?? String(approval.prompt_revision ?? 0);
  return {
    key: `approval:${id}`,
    source: "approval",
    title: callApprovalTitle(approval),
    subtitle: approval.items
      .map((item) => item.summary)
      .filter(Boolean)
      .slice(0, 2)
      .join(" · "),
    group: "needs_you",
    chip: "Approve call",
    attention: "needs_you",
    parentKey: null,
    childAttention: 0,
    childCount: 0,
    canStop: false,
    anchorSeq: null,
    health: null,
    pendingRequests: approval.requests,
    sortAt: Number.MAX_SAFE_INTEGER,
    diag: {
      source: "approval",
      entity: id,
      execution: null,
      incarnation: null,
      sourceRevision:
        approval.prompt_revision === undefined ? null : String(approval.prompt_revision),
      observedSeq: null,
      anchorSeq: null,
      reconciledBy: null,
      reconciledAt: null,
    },
    approval,
  };
}

/** Roll nested attention into ancestors so `(+N)` cannot hide a blocked
 *  child, and count direct children. */
export function rollUpChildren(tasks: TaskSummary[]): TaskSummary[] {
  const byKey = new Map(tasks.map((task) => [task.key, { ...task }]));
  for (const task of byKey.values()) {
    let parent = task.parentKey ? byKey.get(task.parentKey) : undefined;
    if (parent) parent.childCount += 1;
    const attention = task.attention !== "none" ? 1 : 0;
    const seen = new Set<string>([task.key]);
    while (parent && attention > 0 && !seen.has(parent.key)) {
      seen.add(parent.key);
      parent.childAttention += attention;
      parent = parent.parentKey ? byKey.get(parent.parentKey) : undefined;
    }
  }
  return tasks.map((task) => byKey.get(task.key) ?? task);
}

export type TaskSection = "needs_you" | "active" | "ended";

export function taskSection(task: TaskSummary): TaskSection {
  if (task.group === "needs_you" || task.attention === "needs_you" || failureNeedsAttention(task))
    return "needs_you";
  if (terminalGroup(task.group) || task.group === "unavailable") return "ended";
  return "active";
}

export const TASK_SECTION_LABEL: Record<TaskSection, string> = {
  needs_you: "Needs you",
  active: "Active",
  ended: "Ended",
};

/** Sections in display order with their tasks, newest first inside each. */
export function groupTasks(
  tasks: readonly TaskSummary[],
): { section: TaskSection; tasks: TaskSummary[] }[] {
  const order: TaskSection[] = ["needs_you", "active", "ended"];
  return order
    .map((section) => ({
      section,
      tasks: tasks
        .filter((task) => taskSection(task) === section)
        .sort((a, b) => b.sortAt - a.sortAt || a.key.localeCompare(b.key)),
    }))
    .filter((entry) => entry.tasks.length > 0);
}

/** The live list omits zero summaries; only a live connection may infer zero. */
export function reconcileWatchAttention(
  watch: PeerWatch,
  target: SessionMeta | undefined,
  live: boolean,
  calls: ReadonlySet<string>,
): PeerWatch {
  if (!live || !target || watch.attention === "offline") return watch;
  const canWait =
    !target.closing &&
    target.trashed_at_ms === undefined &&
    !["exited", "crashed", "interrupted"].includes(target.status);
  const attention =
    (canWait && calls.has(target.id)) || (target.attention?.approvals ?? 0) > 0
      ? "approval"
      : (target.attention?.questions ?? 0) > 0
        ? "question"
        : null;
  return attention === watch.attention ? watch : { ...watch, attention };
}

function watchExecutionMachine(target: SessionMeta): string | undefined {
  const binding = target.execution_binding;
  if (binding === undefined) return target.machine_id;
  if (
    binding &&
    typeof binding === "object" &&
    "execution_machine_id" in binding &&
    typeof binding.execution_machine_id === "string"
  ) {
    return binding.execution_machine_id;
  }
  return undefined;
}

function watchSummary(
  watch: PeerWatch,
  target: SessionMeta,
  options: readonly ConfigOption[] | undefined,
  unreachable: boolean,
): TaskSummary {
  const preset = options
    ? activeRunConfigPreset(
        runConfigPresets(
          target.provider,
          options,
          target.provider_version,
          target.provider_generation_digest,
        ),
        options,
      )?.name
    : watch.preset;
  const key = `watch:${JSON.stringify([watch.target, watch.prompt])}`;
  const attention = watch.attention === "offline" || !unreachable ? watch.attention : null;
  const stage =
    attention === "approval"
      ? "Approval"
      : attention === "question"
        ? "Question"
        : attention === "offline"
          ? "Machine offline"
          : watch.state === "queued"
            ? "Queued"
            : "Running";
  return {
    key,
    source: "watch",
    title: target.title || providerLabel(target.provider),
    subtitle: [watch.task_id, watch.kind === "create" ? "Brief" : "Message", preset, stage]
      .filter(Boolean)
      .join(" · "),
    group: attention ? "needs_you" : unreachable ? "not_reporting" : "active",
    chip: attention ? "Needs you" : unreachable ? "Not reporting" : stage,
    attention: attention ? "needs_you" : "none",
    parentKey: null,
    childAttention: 0,
    childCount: 0,
    canStop: false,
    anchorSeq: null,
    health: unreachable ? "Reconnecting" : null,
    pendingRequests: 0,
    sortAt: watch.started_at_ms,
    diag: {
      source: "watch",
      entity: key,
      execution: null,
      incarnation: null,
      sourceRevision: null,
      observedSeq: null,
      anchorSeq: null,
      reconciledBy: null,
      reconciledAt: null,
    },
    watch: {
      target: target.id,
      provider: target.provider,
      providerVersion: target.provider_version,
      providerDigest: target.provider_generation_digest,
      startedAt: watch.started_at_ms,
      attention,
      attentionSince: watch.attention_since_ms,
      taskId: watch.task_id,
      model:
        options?.find((option) => option.id === "model")?.currentValue?.toString() ?? watch.model,
      reasoning:
        options
          ?.find((option) => ["reasoning_effort", "effort", "thought_level"].includes(option.id))
          ?.currentValue?.toString() ?? watch.reasoning,
      preset,
      state: watch.state,
      machine: target.machine_id,
      executionMachine: watchExecutionMachine(target),
      contextPercent:
        target.context_size &&
        target.context_size > 0 &&
        target.context_used !== undefined &&
        !contextStaleAfterCompaction(target)
          ? Math.min(
              100,
              Math.max(0, Math.round((target.context_used / target.context_size) * 100)),
            )
          : undefined,
    },
  };
}

export interface TaskInputs {
  subagents: readonly {
    subagent: Subagent;
    anchorSeq: number | null;
    reconciledBy: ReconciledBy | null;
    reconciledAt: number | null;
  }[];
  calls: readonly ManagedCallSummary[];
  watches?: readonly PeerWatch[];
  watchTargets?: readonly SessionMeta[];
  watchTargetConfigs?: ReadonlyMap<string, readonly ConfigOption[]>;
  callAnchors?: ReadonlyMap<string, number>;
  approval: CallApproval | null;
  pending: readonly PendingPermission[];
  stopping?: ReadonlySet<string>;
  unreachableMachines?: ReadonlySet<string>;
  callsStale?: boolean;
  acknowledged?: (key: string, marker: string) => boolean;
  now?: number;
}

export function buildTaskSummaries(inputs: TaskInputs): TaskSummary[] {
  const pendingByChild = new Map<string, number>();
  for (const request of inputs.pending) {
    if (request.subagentId) {
      pendingByChild.set(request.subagentId, (pendingByChild.get(request.subagentId) ?? 0) + 1);
    }
  }
  const tasks: TaskSummary[] = [];
  for (const entry of inputs.subagents) {
    tasks.push(
      subagentSummary(entry.subagent, {
        pendingRequests: pendingByChild.get(entry.subagent.id) ?? 0,
        stopping: inputs.stopping?.has(subagentKey(entry.subagent.id)) ?? false,
        anchorSeq: entry.anchorSeq,
        reconciledBy: entry.reconciledBy,
        reconciledAt: entry.reconciledAt,
        ...(inputs.acknowledged ? { acknowledged: inputs.acknowledged } : {}),
      }),
    );
  }
  for (const call of inputs.calls) {
    const machine = call.runtime_machine_id ?? call.placement.machine_id;
    tasks.push(
      callSummary(call, {
        anchorSeq: inputs.callAnchors?.get(call.call_id) ?? null,
        machineUnreachable: inputs.unreachableMachines?.has(machine) ?? false,
        stale: inputs.callsStale ?? false,
        ...(inputs.acknowledged ? { acknowledged: inputs.acknowledged } : {}),
        ...(inputs.now === undefined ? {} : { now: inputs.now }),
      }),
    );
  }
  if (inputs.approval) tasks.push(approvalSummary(inputs.approval));
  if (inputs.watches?.length) {
    const targets = new Map(inputs.watchTargets?.map((target) => [target.id, target]));
    for (const watch of inputs.watches) {
      const target = targets.get(watch.target);
      if (!target) continue;
      // Session metadata's Machine runs the agent even when tools run elsewhere.
      const unreachable =
        target.machine_id !== undefined && inputs.unreachableMachines?.has(target.machine_id);
      const summary = watchSummary(
        watch,
        target,
        inputs.watchTargetConfigs?.get(target.id),
        Boolean(unreachable),
      );
      if (
        summary.watch?.attention === "offline" &&
        inputs.acknowledged?.(ackKey(summary), ackMarker(summary))
      ) {
        summary.group = "not_reporting";
        summary.attention = "none";
        summary.acknowledgedBlocker = true;
      }
      tasks.push(summary);
    }
  }
  return rollUpChildren(tasks);
}

export interface BarSummary {
  working: number;
  /** Active rows whose source lost contact: never counted as working. */
  notReporting: number;
  needsYou: number;
  failed: number;
  /** The task the bar names: needs-you first, then the newest active one. */
  lead: TaskSummary | null;
  /** The legacy aggregate exceeds the working subagent rows (§6.3). */
  extraActivity: boolean;
  visible: boolean;
}

/** The one-line bar. It counts only TaskSummary items; the legacy
 *  `background_tasks` count (max(native, working subagents)) is never added,
 *  only shown as a neutral mark when it exceeds the working subagent rows. */
export function barSummary(tasks: readonly TaskSummary[], backgroundTasks = 0): BarSummary {
  const active = tasks.filter((task) => taskSection(task) === "active");
  const notReporting = active.filter((task) => task.group === "not_reporting").length;
  const working = active.length - notReporting;
  const needsYou = tasks.filter((task) => task.group === "needs_you").length;
  const failed = tasks.filter((task) => failureNeedsAttention(task)).length;
  const lead =
    tasks.find((task) => task.group === "needs_you") ??
    [...tasks]
      .filter((task) => taskSection(task) === "active")
      .sort((a, b) => b.sortAt - a.sortAt)[0] ??
    tasks.find(failureNeedsAttention) ??
    null;
  const extraActivity =
    backgroundTasks > active.filter((task) => task.source !== "approval").length;
  return {
    working,
    notReporting,
    needsYou,
    failed,
    lead,
    extraActivity,
    visible: active.length > 0 || needsYou > 0 || failed > 0 || extraActivity,
  };
}

/** The Call anchor rows of a transcript, by call id. */
export function callAnchorsOf(
  items: readonly RenderItem[],
): Map<string, { key: string; seq: number; requestId: string; operation: string | null }> {
  const anchors = new Map<
    string,
    { key: string; seq: number; requestId: string; operation: string | null }
  >();
  for (const item of items) {
    if (item.kind === "call") {
      anchors.set(item.callId, {
        key: item.key,
        // A row placed behind its tool card has that card's position and a half.
        seq: Math.floor(Number(item.key)),
        requestId: item.requestId,
        operation: item.origin.kind === "mcp" ? item.origin.operation : null,
      });
    }
  }
  return anchors;
}

/** The tool card that started a call through MCP (`cowboy_execute` with this
 *  operation). Only structured `rawInput` links; output text never does. */
export function originToolKey(items: readonly RenderItem[], requestId: string): string | null {
  if (!requestId) return null;
  for (const item of items) {
    if (item.kind !== "tool") continue;
    const input =
      item.rawInput && typeof item.rawInput === "object"
        ? (item.rawInput as Record<string, unknown>)
        : null;
    if (!input) continue;
    const action = input["action"];
    if (input["operation"] === requestId && (action === "calls.start" || action === "review.start"))
      return item.key;
  }
  return null;
}

// ---------------------------------------------------------------------------
export {
  callHumanBlocker,
  failureAckMarker,
  acknowledgeTask,
  acknowledgedInSession,
  canAcknowledge,
  receiveTaskAcknowledgements,
  setAcknowledgementTransport,
  useAcknowledgements,
  type TaskAcknowledgement,
} from "./backgroundTaskAcknowledgements";

// ---------------------------------------------------------------------------
// Deep links

/** `#task=<key>` opens that task's detail. */
export function taskKeyFromHash(hash: string): string | null {
  const match = /(?:^#|&)task=([^&]+)/.exec(hash);
  if (!match?.[1]) return null;
  try {
    const key = decodeURIComponent(match[1]);
    return /^(subagent|call|approval):[^\s]{1,300}$/.test(key) ? key : null;
  } catch {
    return null;
  }
}

export function taskHash(key: string): string {
  return `#task=${encodeURIComponent(key)}`;
}
