// Fold a session's flat event log into an ordered list of render items:
// coalesced messages/thoughts, tool calls (status updated in place), the
// latest plan, and unresolved permission requests. This is the multi-agent
// transcript model — no code editor / file tree / git, just the conversation.

import { elicitationOf } from "./elicitation";
import { answerLines } from "./questionDraft";
import { CALL_ANCHOR_UPDATE } from "./streamFold";
import {
  assistantMessage,
  deriveStreaming,
  rememberStreamEnd,
  type StreamCursor,
  visibleRow,
} from "./deriveStreaming";
import { docCardOfNotice } from "./pinnedDocs/docCard";
import { placeNotice, widgetOfNotice } from "./widgets/widgetRows";
import { crashDetailsMatch, prettifyCrashDetail, rpcErrorKind } from "./crashDetail";
import { isRecoverableLiveTurnFailure } from "./turnRecovery";
import type { Envelope } from "./protocol";
import { shouldPaintTranscriptLifecycle } from "./transcriptLoadingPresentation";
import { isTurnActivityUpdate } from "./turnWaiting";
import { contextBoundaryItem, isContextBoundary } from "./contextBoundaries";
import { resultStatus } from "./tools/result";
import {
  mergeSubagent,
  newerSubagent,
  orphanedSubagent,
  requestingSubagent,
  scopedToolKey,
  subagentOf,
} from "./subagents";
import { isHumanPrompt, resolvePromptOrigin, stripLinkedSessionContext } from "./promptOrigin";
import {
  callAnchorOrigin,
  chunkOf,
  DERIVE_CACHE,
  envelopeEndsMessage,
  isUnoriginatedPromptReplay,
  lastStreamTarget,
  pushChunk,
  pushThoughtText,
  type RenderItem,
  shareUnchangedRows,
  standardToolNameOf,
  textOf,
  thoughtSectionsOf,
  toolContentOf,
  toolInputOf,
  toolNameOf,
} from "./deriveChunks";
import {
  COMPACTING_NOTICE,
  isCompactionCommandText,
  isCompactionCompletionText,
  isSteeringEcho,
  messageText,
  permissionRequestKind,
  permissionWaiterGone,
  titleOfToolCall,
  toolCallIdOf,
} from "./deriveTailSelectors";

export {
  isHumanPrompt,
  isInternalRuntimePrompt,
  type PromptActor,
  type PromptOrigin,
  resolvePromptOrigin,
} from "./promptOrigin";
export {
  type CallAnchorOrigin,
  type ContentChunk,
  linkTimeline,
  type RenderItem,
  toolNameOf,
} from "./deriveChunks";
export {
  COMPACTING_NOTICE,
  type CurrentPlan,
  forkableAnswerKeys,
  isCompactionCommandText,
  isCompactionCompletionText,
  latestPendingPermission,
  latestPlan,
  type PendingPermission,
  pendingPermissions,
} from "./deriveTailSelectors";

export function derive(timeline: Envelope[]): RenderItem[] {
  const cached = DERIVE_CACHE.get(timeline);
  if (cached) return cached;
  const streamed = deriveStreaming(timeline);
  if (streamed) return streamed;
  const items: RenderItem[] = [];
  const nativeTools = new ContextTools(items);
  const permIndex = new Map<string, number>();
  const compactionIndex = new Map<string, number>();
  const subagentIndex = new Map<string, number>();
  // The seq that last informed each subagent row: the Controller's receipt seq
  // when stamped, else the envelope's own (legacy) position (I2/I3).
  const subagentSeen = new Map<string, number>();
  let workerBoundarySeq = -1;
  const callIndex = new Map<string, number>();
  const runtimeFailures = new Set<Extract<RenderItem, { kind: "lifecycle" }>>();

  // Coalesce consecutive chunks of the same role/thought into one item.
  let cursor: StreamCursor | null = null;
  let lastHumanUser: Extract<RenderItem, { kind: "message" }> | undefined;
  let promptReplayOffset = 0;
  // The tagged first block may be unrenderable. Keep its delivery identity
  // until a visible block arrives, including across non-painted lifecycle frames.
  let userCmid: string | undefined;

  for (const env of timeline) {
    if (
      env.kind === "update" &&
      env.update.sessionUpdate !== "user_message_chunk" &&
      isTurnActivityUpdate(env.update.sessionUpdate)
    )
      userCmid = undefined;
    if (envelopeEndsMessage(env)) {
      cursor = null;
      userCmid = undefined;
    }

    switch (env.kind) {
      case "update": {
        const u = env.update;
        if (isContextBoundary(u.sessionUpdate) || u.sessionUpdate === "cowboy_fork_origin") {
          if (isContextBoundary(u.sessionUpdate)) nativeTools.nextContext();
          const item = contextBoundaryItem(u, String(env.seq));
          if (item) items.push(item);
          if (item && item.kind !== "cleared") cursor = null;
          userCmid = undefined;
          break;
        }
        switch (u.sessionUpdate) {
          case "agent_message_chunk":
          case "user_message_chunk": {
            const role = u.sessionUpdate === "user_message_chunk" ? "user" : "assistant";
            if (role === "assistant") userCmid = undefined;
            else if (env.cmid !== undefined) userCmid = env.cmid;
            let chunk = chunkOf(u);
            if (role === "user" && chunk?.type === "text") {
              const text = stripLinkedSessionContext(chunk.text, userCmid);
              if (!text && text !== chunk.text) break;
              if (text !== chunk.text) chunk = { ...chunk, text };
            }
            if (!chunk) break;
            if (
              role === "user" &&
              env.cmid === undefined &&
              isUnoriginatedPromptReplay(u, chunk, lastHumanUser, promptReplayOffset)
            ) {
              promptReplayOffset += 1;
              break;
            }
            const last = lastStreamTarget(items);
            const messageId = typeof u.messageId === "string" ? u.messageId : undefined;
            if (
              cursor?.kind === "message" &&
              cursor.role === role &&
              cursor.messageId === messageId &&
              last?.kind === "message" &&
              (role !== "user" || last.cmid === userCmid)
            ) {
              pushChunk(last, chunk);
              last.lastSeq = env.seq;
            } else {
              const text = chunk.type === "text" ? chunk.text : "";
              items.push(
                role === "assistant"
                  ? assistantMessage(env.seq, chunk, messageId)
                  : {
                      kind: "message",
                      role,
                      chunks: [chunk],
                      key: String(env.seq),
                      lastSeq: env.seq,
                      origin: resolvePromptOrigin(u, text),
                      ...(userCmid !== undefined ? { cmid: userCmid } : {}),
                      ...(isSteeringEcho(u) ? { steered: true } : {}),
                    },
              );
              cursor = { kind: "message", role, ...(messageId ? { messageId } : {}) };
            }
            if (role === "user") {
              const accepted = items.at(-1);
              if (accepted?.kind === "message" && isHumanPrompt(accepted.origin)) {
                lastHumanUser = accepted;
                promptReplayOffset = 0;
              }
            }
            break;
          }
          case "agent_thought_chunk": {
            const text = textOf(u);
            const last = lastStreamTarget(items);
            if (cursor?.kind === "thought" && last?.kind === "thought") {
              pushThoughtText(last, text);
            } else {
              items.push({
                kind: "thought",
                sections: thoughtSectionsOf(text),
                key: String(env.seq),
              });
              cursor = { kind: "thought", role: "assistant" };
            }
            break;
          }
          case "tool_call": {
            const id = u.toolCallId ?? "";
            items.push({
              kind: "tool",
              key: String(env.seq),
              id,
              title: u.title ?? id,
              toolKind: u.kind ?? "other",
              toolName: toolNameOf(u),
              status: u.status ?? "pending",
              rawInput: toolInputOf(u),
              content: toolContentOf(u),
            });
            nativeTools.index.set(id, items.length - 1);
            rememberTerminalAliases(u, id, nativeTools.aliases);
            break;
          }
          case "tool_call_update": {
            const id = u.toolCallId ?? "";
            rememberTerminalAliases(u, id, nativeTools.aliases);
            const idx = nativeTools.index.get(id);
            const existing = idx === undefined ? undefined : items[idx];
            if (u.status === "completed" || u.status === "failed") {
              // The request's own resolution row can be missing; a tool that
              // reached a terminal status is no longer asking.
              const tKey = scopedToolKey(u, id);
              for (const asked of (tKey !== null ? nativeTools.permissions.get(tKey) : undefined) ??
                []) {
                const marker = items[asked];
                if (marker?.kind === "permission" && !marker.resolved) marker.resolved = true;
              }
            }
            if (existing && existing.kind === "tool") {
              if (u.status) existing.status = u.status;
              if (u.title) existing.title = u.title;
              // A later standard name corrects a heuristic one; otherwise the
              // first name the call reported stays.
              const standard = standardToolNameOf(u);
              if (standard) existing.toolName = standard;
              else if (!existing.toolName) existing.toolName = toolNameOf(u);
              const input = toolInputOf(u);
              const content = toolContentOf(u);
              if (input !== undefined) existing.rawInput = input;
              if (content !== undefined) existing.content = content;
            }
            break;
          }
          case "compaction_update":
          case "compaction_summary_chunk": {
            const id = typeof u["compactionId"] === "string" ? u["compactionId"] : "";
            const idx = compactionIndex.get(id);
            let item = idx === undefined ? undefined : items[idx];
            if (item?.kind !== "compaction") {
              // The status defaults to in progress: a summary chunk may arrive
              // before its compaction's first lifecycle update.
              item = {
                kind: "compaction",
                key: String(env.seq),
                id,
                status: "in_progress",
                summary: "",
                error: null,
                completedSeq: 0,
              };
              items.push(item);
              compactionIndex.set(id, items.length - 1);
            }
            if (u.sessionUpdate === "compaction_summary_chunk") {
              item.summary += textOf(u);
            } else {
              if (typeof u.status === "string") item.status = u.status;
              if (typeof u["summary"] === "string") item.summary = u["summary"];
              if (typeof u["error"] === "string") item.error = u["error"];
              if (item.status === "completed") item.completedSeq = env.seq;
            }
            cursor = null;
            break;
          }
          case "_cowboy.doc_card":
          case "notice": {
            const docCard = docCardOfNotice(u);
            const title =
              (typeof u.title === "string" ? u.title.trim() : "") || docCard?.title || "";
            if (!title) break;
            const description = typeof u["description"] === "string" ? u["description"].trim() : "";
            placeNotice(items, {
              kind: "notice",
              key: String(env.seq),
              title,
              description: description || null,
              severity: typeof u["severity"] === "string" ? u["severity"] : "info",
              widget: widgetOfNotice(u),
              ...(docCard ? { docCard } : {}),
            });
            cursor = null;
            break;
          }
          case "cowboy_subagent": {
            // Out of band: a subagent row never ends the parent's message.
            const subagent = subagentOf(u);
            if (!subagent) break;
            const idx = subagentIndex.get(subagent.id);
            const existing = idx === undefined ? undefined : items[idx];
            const seen = subagent.observedSeq ?? env.seq;
            if (existing?.kind === "subagent") {
              if (newerSubagent(existing.subagent, subagent)) {
                existing.subagent = mergeSubagent(existing.subagent, subagent);
                subagentSeen.set(subagent.id, seen);
              }
            } else {
              items.push({ kind: "subagent", key: String(env.seq), subagent });
              subagentIndex.set(subagent.id, items.length - 1);
              subagentSeen.set(subagent.id, seen);
            }
            break;
          }
          case CALL_ANCHOR_UPDATE: {
            // Out of band, like a subagent row: one row per accepted Call.
            const callId = u["callId"];
            if (typeof callId !== "string" || !callId || callIndex.has(callId)) break;
            items.push({
              kind: "call",
              key: String(env.seq),
              callId,
              requestId: typeof u["requestId"] === "string" ? u["requestId"] : "",
              origin: callAnchorOrigin(u["origin"]),
              approvalRequestId:
                typeof u["approvalRequestId"] === "string" ? u["approvalRequestId"] : null,
            });
            callIndex.set(callId, items.length - 1);
            break;
          }
          // `plan` is NOT rendered inline — it's surfaced by the pinned PlanDock
          // above the composer (see latestPlan). It updates latest-wins anyway,
          // so an inline card would just be a duplicate that scrolls away.
          default:
            // available_commands_update / current_mode_update: metadata, not
            // rendered in the transcript for v1.
            break;
        }
        break;
      }
      case "permission_request": {
        items.push(permissionRow(env));
        permIndex.set(env.request_id, items.length - 1);
        const asking = scopedToolKey(env.tool_call, toolCallIdOf(env.tool_call));
        if (asking !== null) {
          (
            nativeTools.permissions.get(asking) ??
            nativeTools.permissions.set(asking, []).get(asking)!
          ).push(items.length - 1);
        }
        break;
      }
      case "permission_resolved": {
        const idx = permIndex.get(env.request_id);
        const p = idx === undefined ? undefined : items[idx];
        if (p && p.kind === "permission") {
          p.resolved = true;
          p.chosen = env.option_id;
          if (p.questions && env.answer && env.option_id === "accept")
            p.answer = answerLines(env.answer, new Map(p.questions));
        }
        break;
      }
      case "lifecycle": {
        if (permissionWaiterGone(env.status)) closePermissions(items, permIndex, true);
        workerBoundarySeq = foldLifecycleEnvelope(env, items, runtimeFailures, workerBoundarySeq);
        break;
      }
      case "turn_end": {
        closePermissions(items, permIndex, false);
        foldTurnEndEnvelope(env, items);
        break;
      }
    }
  }
  rememberStreamEnd(timeline, cursor, items);
  // Drop thought items that never accrued any text. An `agent_thought_chunk`
  // with empty/unsupported content (some agents emit a thinking-block *marker*
  // with no text on a trivial turn) would otherwise leave a `text: ""` thought
  // that ItemView renders as a perpetual loading spinner — it kept "thinking"
  // forever, even after the turn ended, because that render path isn't gated on
  // session status. The transient "thinking, no text yet" state is covered by
  // the trailing indicator instead, so an empty thought carries nothing.
  const filtered = nativeTools.finish().filter(visibleRow);
  finalizeRows(filtered, subagentSeen, workerBoundarySeq);
  const result = shareUnchangedRows(timeline, filtered);
  DERIVE_CACHE.set(timeline, result);
  return result;
}

function finalizeRows(
  filtered: RenderItem[],
  subagentSeen: Map<string, number>,
  workerBoundarySeq: number,
): void {
  for (const item of filtered) {
    if (item.kind === "tool") item.status = resultStatus(item.status, item.content);
    if (
      item.kind === "subagent" &&
      (subagentSeen.get(item.subagent.id) ?? Number.POSITIVE_INFINITY) < workerBoundarySeq
    ) {
      item.subagent = orphanedSubagent(item.subagent);
    }
  }
}

// Terminal notifications may precede the actual tool announcement, including
// in persisted v2 history. Keep standalone terminals, but prefer the real tool
// and its result whenever the adapter declares an association.
function rememberTerminalAliases(
  update: Record<string, unknown>,
  id: string,
  aliases: Map<string, string>,
): void {
  if (!id || id.startsWith("acp-terminal:")) return;
  aliases.set(`acp-terminal:${id}`, id);
  const meta = update._meta as Record<string, { terminal_id?: unknown }> | undefined;
  for (const key of ["terminal_info", "terminal_exit", "terminal_output"]) {
    const terminal = meta?.[key]?.terminal_id;
    if (typeof terminal === "string") aliases.set(`acp-terminal:${terminal}`, id);
  }
  if (!Array.isArray(update.content)) return;
  for (const block of update.content) {
    if (block?.type === "terminal" && typeof block.terminalId === "string") {
      aliases.set(`acp-terminal:${block.terminalId}`, id);
    }
  }
}

/** Native tool identities and terminal aliases are local to a context.
 * Resolve terminal associations before retiring each scope without shifting
 * row indices used by the rest of the fold. */
class ContextTools {
  readonly index = new Map<string, number>();
  readonly aliases = new Map<string, string>();
  readonly permissions = new Map<string, number[]>();
  private readonly hidden = new Set<RenderItem>();
  private start = 0;

  constructor(private readonly items: RenderItem[]) {}

  nextContext(): void {
    this.collapse();
    this.index.clear();
    this.aliases.clear();
    this.permissions.clear();
    this.start = this.items.length;
  }

  finish(): RenderItem[] {
    this.collapse();
    return this.items.filter((item) => !this.hidden.has(item));
  }

  private collapse(): void {
    for (let i = this.start; i < this.items.length; i++) {
      const item = this.items[i];
      if (item?.kind !== "tool") continue;
      const target = this.aliases.get(item.id);
      const index = target === undefined ? undefined : this.index.get(target);
      const real = index === undefined ? undefined : this.items[index];
      if (real?.kind !== "tool") continue;
      if (real.content === undefined) real.content = item.content;
      this.hidden.add(item);
    }
  }
}

function foldLifecycleEnvelope(
  env: Extract<Envelope, { kind: "lifecycle" }>,
  items: RenderItem[],
  runtimeFailures: Set<Extract<RenderItem, { kind: "lifecycle" }>>,
  workerBoundarySeq: number,
): number {
  let nextBoundary = workerBoundarySeq;
  if (env.status === "running" || env.status === "busy") {
    for (const failure of runtimeFailures) {
      if (failure.status === "crashed" && !failure.turnFailure) {
        failure.recovered = true;
      }
    }
    runtimeFailures.clear();
  }
  if (env.status === "crashed" || env.status === "interrupted") {
    settleOutstandingTools(items, "interrupted");
  }
  if (permissionWaiterGone(env.status) || env.status === "starting") {
    nextBoundary = env.seq;
  }
  if (shouldPaintTranscriptLifecycle(env.status)) {
    const previous = items.at(-1);
    if (
      previous?.kind === "lifecycle" &&
      !previous.recovered &&
      (previous.status === env.status || previous.turnFailure) &&
      (previous.detail === env.detail ||
        previous.detail === null ||
        (env.detail === null && !isRecoverableLiveTurnFailure(previous.detail)) ||
        crashDetailsMatch(previous.detail, env.detail))
    ) {
      if (env.detail !== null) previous.detail = env.detail;
      previous.status = env.status;
      previous.key = String(env.seq);
      if (env.status === "crashed" && !previous.turnFailure) runtimeFailures.add(previous);
    } else {
      const failure: Extract<RenderItem, { kind: "lifecycle" }> = {
        kind: "lifecycle",
        status: env.status,
        detail: env.detail,
        key: String(env.seq),
      };
      items.push(failure);
      if (env.status === "crashed") runtimeFailures.add(failure);
    }
  }
  return nextBoundary;
}

function foldTurnEndEnvelope(
  env: Extract<Envelope, { kind: "turn_end" }>,
  items: RenderItem[],
): void {
  const error = /^error(?::\s*(.*))?$/is.exec(env.stop_reason);
  const failure = error ? error[1]?.trim() || null : undefined;
  const interrupted =
    failure !== undefined ||
    /^refusal$/i.test(env.stop_reason) ||
    /cancel|interrupt/i.test(env.stop_reason);
  settleOutstandingTools(items, interrupted ? "interrupted" : "completed");
  if (failure !== undefined) {
    const previous = items.at(-1);
    if (
      failure &&
      rpcErrorKind(failure) &&
      previous?.kind === "message" &&
      previous.role === "assistant" &&
      previous.chunks.length === 1 &&
      previous.chunks[0]?.type === "text" &&
      previous.chunks[0].text.trim() === prettifyCrashDetail(failure)
    ) {
      items.pop();
    }
    items.push({
      kind: "lifecycle",
      status: "interrupted",
      detail: failure,
      turnFailure: true,
      key: String(env.seq),
    });
  }
}

function settleOutstandingTools(items: RenderItem[], status: string): void {
  for (const item of items) {
    if (item.kind === "tool" && (item.status === "pending" || item.status === "in_progress")) {
      item.status = status;
    } else if (item.kind === "compaction" && item.status === "in_progress") {
      // A compaction cannot outlive its turn; never leave it spinning.
      item.status = status === "interrupted" ? "cancelled" : "completed";
    }
  }
}

/// The session's current plan, or null if it has none.

export function latestCompactionCompletionSeq(timeline: Envelope[]): number {
  const items = derive(timeline);
  for (let index = items.length - 1; index >= 0; index -= 1) {
    const item = items[index];
    if (item?.kind === "compaction" && item.status === "completed") {
      return item.completedSeq;
    }
    if (item?.kind !== "message" || item.role !== "assistant") continue;
    const text = messageText(item);
    if (text && isCompactionCompletionText(text)) return Number(item.key);
  }
  return 0;
}

export function isCompactionCompletionTail(timeline: Envelope[]): boolean {
  const last = derive(timeline).at(-1);
  if (last?.kind === "compaction") return last.status === "completed";
  if (last?.kind !== "message" || last.role !== "assistant") return false;
  const text = messageText(last);
  return text !== null && isCompactionCompletionText(text);
}

/// True only while the user's compact command is still the live tail. The
/// Transcript needs a synthetic live-edge widget for this brief state because
/// it hides the command message itself. Once the agent's `COMPACTING_NOTICE`
/// arrives, that assistant message owns the visible widget and this becomes
/// false so the same lifecycle is not rendered twice.
export function isCompactionRequestTail(timeline: Envelope[]): boolean {
  const last = derive(timeline).at(-1);
  if (last?.kind !== "message" || last.role !== "user") return false;
  const text = messageText(last);
  return text !== null && isCompactionCommandText(text);
}

/// True while a compaction is running RIGHT NOW — the `COMPACTING_NOTICE` message
/// is the live tail of the turn. Once the agent continues (a new item follows) or
/// the turn ends, the tail changes and this goes false. The composer uses it to
/// disable + spin its Compact button so you can't fire a second /compact mid-run
/// (mirrors the Transcript's active CompactingWidget). Pair with `busy` at the
/// call site — a persisted notice sitting as the last item of an IDLE, ended turn
/// is scrollback, not an in-flight compaction.
export function isCompactingTail(timeline: Envelope[]): boolean {
  const items = derive(timeline);
  const last = items[items.length - 1];
  if (last?.kind === "compaction") return last.status === "in_progress";
  if (last?.kind !== "message") return false;
  const text = messageText(last);
  if (text === null) return false;
  return last.role === "assistant" ? text === COMPACTING_NOTICE : isCompactionCommandText(text);
}

function closePermissions(
  items: RenderItem[],
  permIndex: Map<string, number>,
  workerGone: boolean,
) {
  for (const [id, index] of permIndex) {
    const row = items[index];
    if (row?.kind !== "permission" || (!workerGone && row.subagent !== undefined)) continue;
    if (!row.resolved || row.chosen === null) {
      row.resolved = true;
      row.endedUnanswered = true;
    }
    permIndex.delete(id);
  }
}

function permissionRow(env: Extract<Envelope, { kind: "permission_request" }>): RenderItem {
  const subagent = requestingSubagent(env.tool_call);
  const form = elicitationOf(env.tool_call);
  const questions =
    form?.mode === "form" && !form.fields.some((field) => field.secret)
      ? form.fields.map((field): [string, string] => [field.id, field.title])
      : [];
  return {
    kind: "permission",
    key: String(env.seq),
    requestId: env.request_id,
    requestKind: permissionRequestKind(env.tool_call),
    title: titleOfToolCall(env.tool_call),
    ...(questions.length ? { questions } : {}),
    options: env.options,
    resolved: false,
    chosen: null,
    ...(subagent ? { subagent } : {}),
  };
}
