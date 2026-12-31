import { isContextClear } from "./contextBoundaries";
// Stateless timeline selectors: latest plan, pending permissions, compaction notices, and forkable answers.

import { type Elicitation, elicitationOf, hasElicitationPayload } from "./elicitation";
import type { Envelope, PermissionOption, PlanEntry } from "./protocol";
import { isHumanPrompt, resolvePromptOrigin } from "./promptOrigin";
import { requestingSubagent, requestingSubagentId, scopedToolKey } from "./subagents";
import { type RenderItem, textOf } from "./deriveChunks";

export interface CurrentPlan {
  entries: PlanEntry[];
  /// A stable id for this plan: the list of step contents. Unchanged as the
  /// agent flips statuses (in_progress → completed), different when it starts a
  /// genuinely new plan — so manual-dismiss tracking + React identity survive
  /// progress updates but reset for a new task.
  key: string;
  /// True once a user prompt has been sent AFTER this plan was emitted. ACP has
  /// no "plan done/clear" signal, so this ordering fact (every prompt echoes a
  /// `user_message_chunk` — see src/acp.rs) is how we know the plan belongs to a
  /// finished, past exchange rather than the current one.
  supersededByUserTurn: boolean;
  seq: number;
  supersededTurnEnded: boolean;
}

/// The session's current plan (latest ACP `plan` update's entries) + the signals
/// the dock needs to decide whether it's still relevant. A cheap single pass so
/// the pinned PlanDock can read it without deriving the whole transcript. Null
/// when there's no plan / an empty one.
export function latestPlan(timeline: Envelope[]): CurrentPlan | null {
  let entries: PlanEntry[] | null = null;
  let superseded = false;
  let seq = 0;
  let supersededTurnEnded = false;
  for (const env of timeline) {
    if (env.kind === "update" && isContextClear(env.update.sessionUpdate)) {
      entries = null;
      seq = 0;
      supersededTurnEnded = false;
      superseded = false;
    } else if (env.kind === "update" && env.update.sessionUpdate === "plan") {
      entries = env.update.entries ?? [];
      seq = env.seq;
      supersededTurnEnded = false;
      superseded = false; // a fresh plan: reset the "new turn after it" flag
    } else if (
      entries &&
      env.kind === "update" &&
      env.update.sessionUpdate === "user_message_chunk" &&
      isHumanPrompt(resolvePromptOrigin(env.update, textOf(env.update)))
    ) {
      superseded = true; // a human prompt landed after the latest plan
    } else if (superseded && env.kind === "turn_end") {
      supersededTurnEnded = true;
    }
  }
  if (!entries || entries.length === 0) return null;
  return {
    entries,
    key: entries.map((e) => e.content).join("\0"),
    supersededByUserTurn: superseded,
    seq,
    supersededTurnEnded,
  };
}

/// An UNRESOLVED tool-permission request. A cheap single pass (mirrors
/// latestPlan) so the approval surfaces can read it WITHOUT deriving the whole
/// transcript. A request stays pending until its matching
/// `permission_resolved` removes it.
export interface PendingPermission {
  /** Seq of the `permission_request` envelope that asked. */
  seq: number;
  requestId: string;
  requestKind: "permission" | "question";
  title: string;
  options: PermissionOption[];
  /** The form or link an elicitation asks for; null for a tool permission or invalid form. */
  elicitation: Elicitation | null;
  /** True when the payload carried an elicitation Matrix could not validate/render. */
  invalidElicitation?: boolean | undefined;
  /** Title of the subagent that asked, when a child session asked. */
  subagent?: string | undefined;
  /** Child session id of the subagent that asked, when one did. */
  subagentId?: string | undefined;
}
/// Every request still waiting for an answer, oldest first: parallel tool
/// calls each block on their own answer, so the surface answers them in
/// arrival order and shows how many wait.
///
/// `permission_resolved` is the normal end, but a request must not stay on
/// screen because that one row is missing: an answer nobody is waiting for
/// does nothing, which reads as a dead button. A request has also ended when
///   - its id is asked again (ids are the agent's JSON-RPC ids and start over
///     with every agent process, so the earlier asker is gone);
///   - its tool call reached a terminal status (it ran, or was refused);
///   - the turn ended or the worker stopped: nothing is waiting any more.
export function pendingPermissions(timeline: Envelope[]): PendingPermission[] {
  const pending = new Map<string, PendingPermission>();
  const byTool = new Map<string, Set<string>>();
  const drop = (requestId: string): void => {
    pending.delete(requestId);
    for (const [tool, requests] of byTool) {
      requests.delete(requestId);
      if (requests.size === 0) byTool.delete(tool);
    }
  };
  for (const env of timeline) {
    if (env.kind === "permission_request") {
      drop(env.request_id);
      const subagent = requestingSubagent(env.tool_call);
      const subagentId = requestingSubagentId(env.tool_call);
      const elicitation = elicitationOf(env.tool_call);
      const invalidElicitation = elicitation === null && hasElicitationPayload(env.tool_call);
      pending.set(env.request_id, {
        seq: env.seq,
        requestId: env.request_id,
        requestKind: permissionRequestKind(env.tool_call),
        title: titleOfToolCall(env.tool_call),
        options: env.options,
        elicitation,
        ...(invalidElicitation ? { invalidElicitation } : {}),
        ...(subagent ? { subagent } : {}),
        ...(subagentId ? { subagentId } : {}),
      });
      const tKey = scopedToolKey(env.tool_call, toolCallIdOf(env.tool_call));
      if (tKey !== null)
        (byTool.get(tKey) ?? byTool.set(tKey, new Set()).get(tKey)!).add(env.request_id);
    } else if (env.kind === "permission_resolved") {
      drop(env.request_id);
    } else if (pending.size === 0) {
      continue;
    } else if (env.kind === "turn_end") {
      for (const [requestId, request] of pending) {
        if (request.subagent === undefined) drop(requestId);
      }
    } else if (env.kind === "lifecycle") {
      if (permissionWaiterGone(env.status)) {
        pending.clear();
        byTool.clear();
      }
    } else if (
      env.update.sessionUpdate === "tool_call_update" &&
      (env.update.status === "completed" || env.update.status === "failed")
    ) {
      const key = scopedToolKey(env.update, env.update.toolCallId ?? null);
      for (const request of Array.from(((key !== null ? byTool.get(key) : undefined) ?? [])))
        drop(request);
    }
  }
  // Map preserves insertion order.
  return [...pending.values()];
}

/** A worker in one of these states holds no open permission request. */
export function permissionWaiterGone(status: string): boolean {
  return status === "crashed" || status === "interrupted" || status === "exited";
}

export function toolCallIdOf(tc: unknown): string | null {
  if (tc && typeof tc === "object" && "toolCallId" in tc) {
    const id = (tc as { toolCallId?: unknown }).toolCallId;
    if (typeof id === "string" && id.length > 0) return id;
  }
  return null;
}
export function latestPendingPermission(timeline: Envelope[]): PendingPermission | null {
  return pendingPermissions(timeline).at(-1) ?? null;
}

/// Claude Code's auto-compaction notice: while it condenses history it streams a
/// standalone assistant message whose entire text is this literal, then continues
/// the turn under a fresh message. Shared with the Transcript's CompactingWidget.
export const COMPACTING_NOTICE = "Compacting...";

const COMPACTION_COMPLETION_NOTICES = new Set([
  "context compacted.",
  "context compacted to fit the model's context window.",
]);

export function messageText(item: Extract<RenderItem, { kind: "message" }>): string | null {
  if (item.chunks.length === 0 || item.chunks.some((chunk) => chunk.type !== "text")) {
    return null;
  }
  return item.chunks
    .map((chunk) => (chunk.type === "text" ? chunk.text : ""))
    .join("")
    .trim();
}

export function isCompactionCommandText(text: string): boolean {
  const command = text.trim().toLowerCase();
  return command === "/compact" || command === "/compress" || command === "/summarize";
}

export function isCompactionCompletionText(text: string): boolean {
  // Codex ACP currently wraps this notification in Markdown emphasis. Older
  // replayed sessions and other providers can send the same notice as plain
  // text, so compare the semantic content rather than the decoration.
  const normalized = text
    .trim()
    .replace(/^\*+|\*+$/g, "")
    .trim()
    .toLowerCase();
  return COMPACTION_COMPLETION_NOTICES.has(normalized);
}

export function titleOfToolCall(tc: unknown): string {
  if (tc && typeof tc === "object" && "title" in tc) {
    const t = (tc as { title?: unknown }).title;
    if (typeof t === "string") return t;
  }
  return "Permission requested";
}

export function permissionRequestKind(tc: unknown): "permission" | "question" {
  if (elicitationOf(tc) || hasElicitationPayload(tc)) return "question";
  if (!tc || typeof tc !== "object" || !("rawInput" in tc)) return "permission";
  const input = (tc as { rawInput?: unknown }).rawInput;
  if (!input || typeof input !== "object") return "permission";
  const question = (input as { question?: unknown }).question;
  const options = (input as { options?: unknown }).options;
  return typeof question === "string" && Array.isArray(options) ? "question" : "permission";
}

/**
 * Keys of assistant messages a fork may start from: the last assistant
 * message of each turn that has ended, when the agent sent its message ID.
 * The newest turn counts only once the session is no longer working.
 */
export function forkableAnswerKeys(
  items: readonly RenderItem[],
  working: boolean,
): Map<string, string> {
  const keys = new Map<string, string>();
  let last: { key: string; messageId?: string | undefined } | null = null;
  const settle = (): void => {
    if (last?.messageId) keys.set(last.key, last.messageId);
    last = null;
  };
  for (const item of items) {
    if (item.kind === "cleared") {
      keys.clear();
      last = null;
    } else if (item.kind === "message" && item.role === "user") {
      if (!item.steered) settle();
    } else if (item.kind === "message" && item.role === "assistant") {
      const text = messageText(item);
      if (text === COMPACTING_NOTICE || (text !== null && isCompactionCompletionText(text))) {
        continue;
      }
      last = { key: item.key, messageId: item.messageId };
    }
  }
  if (!working) settle();
  return keys;
}

export function isSteeringEcho(update: Record<string, unknown>): boolean {
  const meta = update["_meta"];
  return (
    meta !== null &&
    typeof meta === "object" &&
    (meta as Record<string, unknown>)["cowboyDelivery"] === "current_turn"
  );
}
