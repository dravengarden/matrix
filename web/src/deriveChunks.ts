// Transcript RenderItem types, timeline structural sharing, and chunk/tool extractors.

import { stripImageTokens } from "./attachments";
import type { AcpUpdate, Envelope, PermissionOption, Status } from "./protocol";
import { shouldPaintTranscriptLifecycle } from "./transcriptLoadingPresentation";
import {
  isHumanPrompt,
  isInternalRuntimePrompt,
  parsePromptOrigin,
  type PromptOrigin,
  samePromptOrigin,
} from "./promptOrigin";
import type { Subagent } from "./subagents";
import { carryCoverage } from "./streamFold";
import { toolContent } from "./tools/result";
import type { PinnedDocCard } from "./api/pinnedDocsApi";
import type { WidgetRowData } from "./widgets/widgetRows";

export type ContentChunk =
  | { type: "text"; text: string }
  | { type: "image"; src: string; alt?: string }
  | { type: "file"; name: string; mimeType?: string };

// Every item carries a STABLE `key` — the seq of the envelope that first
// created it (coalesced message/thought items keep their first chunk's seq).
// The transcript keys rows by this so prepending older history (which shifts
// every array index) doesn't re-mount/jump the visible rows; index keys can't.
export type RenderItem = { key: string } & (
  | {
      kind: "message";
      /** The oldest visible answer may continue above the loaded window. */
      partialStart?: boolean;
      role: "assistant" | "user";
      chunks: ContentChunk[];
      origin?: PromptOrigin | undefined;
      /** Originating client id on the first `user_message_chunk` of a prompt. */
      cmid?: string | undefined;
      /** Provider message ID of an assistant message, when the agent sends one. */
      messageId?: string | undefined;
      /** A user message steered into the running turn; it does not end it. */
      steered?: boolean | undefined;
      /** Sequence number of the newest envelope coalesced into this message. */
      lastSeq?: number | undefined;
    }
  | { kind: "thought"; sections: string[] }
  | {
      kind: "tool";
      id: string;
      title: string;
      toolKind: string;
      /// Programmatic tool NAME (ACP `name`, else `_meta.<provider>.toolName`;
      /// e.g. "Bash" / "Edit" / codex "shell"), or "" when the agent didn't tag one. Drives the
      /// per-tool renderer in tools/registry; `toolKind` is the ACP fallback.
      toolName: string;
      status: string;
      /// Raw input JSON (tool args), preserved for the expanded card.
      rawInput?: unknown;
      /// Tool result content (text / files / diff) as the upstream sent it.
      content?: unknown;
    }
  | {
      kind: "permission";
      requestId: string;
      requestKind: "permission" | "question";
      title: string;
      options: PermissionOption[];
      resolved: boolean;
      chosen: string | null;
      /** Title of the subagent that asked, when a child session asked. */
      subagent?: string | undefined;
    }
  // One ACP subagent (a child session): its latest snapshot, updated in place.
  | { kind: "subagent"; subagent: Subagent }
  // One accepted Call's idempotent transcript anchor (docs/background-tasks.md
  // I8). Its state comes from the polled Call ledger, never from this row.
  | {
      kind: "call";
      callId: string;
      requestId: string;
      /** The structured origin: an MCP `calls.start` names its operation. */
      origin: CallAnchorOrigin;
      approvalRequestId: string | null;
    }
  | {
      kind: "lifecycle";
      status: Status;
      detail: string | null;
      turnFailure?: boolean;
      recovered?: boolean;
    }
  // "Clear conversation" divider: the agent was reset to a fresh context here.
  // Everything ABOVE is transcript-only (the agent no longer remembers it).
  | { kind: "cleared"; at: number }
  // A typed context compaction (`compaction_update`), negotiated through the
  // `session.compaction` client capability. `summary` accumulates the retained
  // context the agent streams as `compaction_summary_chunk`s.
  | {
      kind: "compaction";
      id: string;
      status: string;
      summary: string;
      error: string | null;
      /// Timeline sequence of the update that completed it, else 0.
      completedSeq: number;
    }
  // An advisory `notice` (`session.notices` client capability), e.g. a model
  // fallback or a rate-limit warning. Not part of the agent's reply.
  | {
      kind: "notice";
      severity: string;
      title: string;
      description: string | null;
      widget?: WidgetRowData | undefined;
      docCard?: PinnedDocCard | undefined;
    }
  // First row of a fork: the agent natively continues this source conversation.
  | { kind: "forked"; sourceSessionId: string; sourceTitle: string; atMessage: boolean }
);

// Store timelines are immutable arrays. Transcript and Composer often derive
// the same array in one render, so share the fold by identity.
export const DERIVE_CACHE = new WeakMap<Envelope[], RenderItem[]>();
const TIMELINE_PARENT = new WeakMap<Envelope[], { ancestor: Envelope[]; streaming: boolean }>();
// A coalesced envelope keeps its first seq. Preserve the newest raw seq
// across history merges too, so late deliveries cannot qualify as appends.
const HIGH_WATER = new WeakMap<Envelope[], number>();

/** Record immutable timeline ancestry so a new derivation can preserve the
 * identity of unchanged render rows. The store calls this whenever it creates
 * a successor array; WeakMap keys keep released history collectible. */
export function linkTimeline(next: Envelope[], previous: Envelope[], live?: Envelope): Envelope[] {
  if (next === previous) return next;
  carryCoverage(next, previous);
  const priorSeq = HIGH_WATER.get(previous) ?? previous.at(-1)?.seq ?? -1;
  HIGH_WATER.set(next, Math.max(priorSeq, live?.seq ?? -1, next.at(-1)?.seq ?? -1));

  // Skip unpainted arrays without retaining a per-token chain. Only the
  // live reducer certifies a tail edit. A batch may skip more replacements
  // of the same envelope. Joined sessions also keep each raw append, so
  // deriveStreaming must validate the entire suffix before using it.
  const pending = TIMELINE_PARENT.get(previous);
  const ancestor = DERIVE_CACHE.has(previous) ? previous : pending?.ancestor;
  if (ancestor) {
    const streaming =
      live?.kind === "update" &&
      live.seq > priorSeq &&
      (live.update.sessionUpdate === "agent_message_chunk" ||
        live.update.sessionUpdate === "agent_thought_chunk") &&
      live.update.content?.type === "text" &&
      (ancestor === previous || (pending?.streaming === true && (
        next.length === previous.length ||
        (live.session_id.startsWith("n-") && previous.length > ancestor.length && next.at(-1) === live)
      )));
    TIMELINE_PARENT.set(next, { ancestor, streaming });
  }
  return next;
}

export function streamingParent(timeline: Envelope[]): Envelope[] | undefined {
  const parent = TIMELINE_PARENT.get(timeline);
  return parent?.streaming ? parent.ancestor : undefined;
}

export function forgetTimelineParent(timeline: Envelope[]): void {
  TIMELINE_PARENT.delete(timeline);
}

function sameChunks(a: ContentChunk[], b: ContentChunk[]): boolean {
  if (a.length !== b.length) return false;
  return a.every((chunk, index) => {
    const other = b[index];
    if (!other || chunk.type !== other.type) return false;
    if (chunk.type === "text") {
      return other.type === "text" && chunk.text === other.text;
    }
    if (chunk.type === "file") {
      return (
        other.type === "file" && chunk.name === other.name && chunk.mimeType === other.mimeType
      );
    }
    return other.type === "image" && chunk.src === other.src && chunk.alt === other.alt;
  });
}

function sameStrings(a: string[], b: string[]): boolean {
  return a.length === b.length && a.every((value, index) => value === b[index]);
}

/** Cheap semantic equality for structural sharing. Large tool payloads stay
 * reference-compared: unchanged envelopes retain their nested object identity,
 * while an actual tool update supplies a new object and must re-render. */
export function sameRenderItem(a: RenderItem, b: RenderItem): boolean {
  if (a.kind !== b.kind || a.key !== b.key) return false;
  switch (a.kind) {
    case "message":
      return (
        b.kind === "message" &&
        a.role === b.role &&
        a.cmid === b.cmid &&
        a.messageId === b.messageId &&
        a.steered === b.steered &&
        samePromptOrigin(a.origin, b.origin) &&
        sameChunks(a.chunks, b.chunks)
      );
    case "thought":
      return b.kind === "thought" && sameStrings(a.sections, b.sections);
    case "tool":
      return (
        b.kind === "tool" &&
        a.id === b.id &&
        a.title === b.title &&
        a.toolKind === b.toolKind &&
        a.toolName === b.toolName &&
        a.status === b.status &&
        Object.is(a.rawInput, b.rawInput) &&
        Object.is(a.content, b.content)
      );
    case "permission":
      return (
        b.kind === "permission" &&
        a.requestId === b.requestId &&
        a.requestKind === b.requestKind &&
        a.title === b.title &&
        a.resolved === b.resolved &&
        a.chosen === b.chosen &&
        a.subagent === b.subagent &&
        Object.is(a.options, b.options)
      );
    case "subagent":
      return (
        b.kind === "subagent" &&
        a.subagent.id === b.subagent.id &&
        a.subagent.revision === b.subagent.revision &&
        a.subagent.observedSeq === b.subagent.observedSeq &&
        a.subagent.state === b.subagent.state &&
        a.subagent.reporting === b.subagent.reporting &&
        a.subagent.cancellable === b.subagent.cancellable
      );
    case "call":
      return (
        b.kind === "call" &&
        a.callId === b.callId &&
        a.requestId === b.requestId &&
        a.origin.kind === b.origin.kind &&
        a.origin.operation === b.origin.operation &&
        a.approvalRequestId === b.approvalRequestId
      );
    case "lifecycle":
      return (
        b.kind === "lifecycle" &&
        a.status === b.status &&
        a.detail === b.detail &&
        a.turnFailure === b.turnFailure &&
        a.recovered === b.recovered
      );
    case "cleared":
      return b.kind === "cleared" && a.at === b.at;
    case "compaction":
      return (
        b.kind === "compaction" &&
        a.id === b.id &&
        a.status === b.status &&
        a.summary === b.summary &&
        a.error === b.error &&
        a.completedSeq === b.completedSeq
      );
    case "notice":
      return (
        b.kind === "notice" &&
        a.severity === b.severity &&
        a.title === b.title &&
        a.description === b.description &&
        a.widget?.stateVersion === b.widget?.stateVersion &&
        (a.docCard === b.docCard || JSON.stringify(a.docCard) === JSON.stringify(b.docCard))
      );
    case "forked":
      return (
        b.kind === "forked" &&
        a.sourceSessionId === b.sourceSessionId &&
        a.sourceTitle === b.sourceTitle &&
        a.atMessage === b.atMessage
      );
  }
}

export function shareUnchangedRows(timeline: Envelope[], items: RenderItem[]): RenderItem[] {
  const parent = TIMELINE_PARENT.get(timeline);
  TIMELINE_PARENT.delete(timeline);
  const previous = parent ? DERIVE_CACHE.get(parent.ancestor) : undefined;
  if (!previous?.length || !items.length) return items;
  const byKey = new Map(previous.map((item) => [item.key, item]));
  let changed = false;
  const shared = items.map((item) => {
    const prior = byKey.get(item.key);
    if (prior && sameRenderItem(prior, item)) {
      changed = true;
      return prior;
    }
    return item;
  });
  return changed ? shared : items;
}

function resourceNameFromUri(uri: string): string {
  const last = uri.split("/").filter(Boolean).pop();
  if (!last) return "attachment";
  try {
    return decodeURIComponent(last);
  } catch {
    return last;
  }
}

/// Convert an ACP content block into a renderable chunk (or null if we don't
/// support that type yet).
export function chunkOf(update: AcpUpdate): ContentChunk | null {
  const c = update.content as
    | undefined
    | {
        type?: string;
        text?: string;
        data?: string;
        url?: string;
        mimeType?: string;
        media_type?: string;
        name?: string;
        uri?: string;
        source?: { type?: string; data?: string; url?: string; media_type?: string };
        resource?: { uri?: string; text?: string; blob?: string; mimeType?: string };
      };
  if (!c) return null;
  if (c.type === "text") {
    // The composer stores placement as `![name](cowboy-att:<id>)`. If that
    // marker ever reaches Markdown, react-markdown paints a dead `<img
    // src="cowboy-att:…">` — the large empty rounded box. Image bytes belong
    // on a sibling image chunk; the visible text must not keep the token.
    return { type: "text", text: stripImageTokens(c.text ?? "") };
  }
  if (c.type === "resource" || c.type === "resource_link") {
    // A file the user attached (embedded resource or link). The agent reads the
    // bytes; the transcript shows a file card, the same way an image shows a
    // thumbnail, so the attachment is visible without being inlined as prose.
    const uri = c.resource?.uri ?? c.uri ?? "";
    const mimeType = c.resource?.mimeType ?? c.mimeType;
    return {
      type: "file",
      name: c.name || resourceNameFromUri(uri),
      ...(mimeType ? { mimeType } : {}),
    };
  }
  if (c.type === "image") {
    // ACP image content blocks have a few shapes; cover both flat
    // {data, mimeType, url} and nested {source: {data|url, media_type}}.
    const src = c.source ?? c;
    if (src.url) {
      return { type: "image", src: src.url };
    }
    if (src.data) {
      const mt = src.media_type ?? c.mimeType ?? "image/png";
      return { type: "image", src: `data:${mt};base64,${src.data}` };
    }
  }
  return null;
}

export function textOf(update: AcpUpdate): string {
  const ch = chunkOf(update);
  return ch?.type === "text" ? ch.text : "";
}

// Codex uses empty HTML comments as separators inside reasoning summaries. Turn
// those provider-internal markers into structure before Markdown sees them, so
// the transcript can render distinct thinking steps without exposing raw HTML.
// Non-empty comments remain part of the text, as do comments in normal messages.
export function thoughtSectionsOf(text: string): string[] {
  return text.split(/<!--\s*-->/g);
}

export function pushThoughtText(item: { sections: string[] }, incoming: string): void {
  // Reparse the unfinished tail together with the next chunk. ACP may split an
  // HTML separator at any byte boundary (`<!--` then ` -->`), and parsing each
  // notification independently would leak that partial marker into the UI.
  const tail = item.sections.pop() ?? "";
  item.sections.push(...thoughtSectionsOf(tail + incoming));
}

/// ACP's standard programmatic tool name (`ToolCall.name` /
/// `ToolCallUpdate.name`, schema 1.8+), when the agent sends one. "" otherwise.
export function standardToolNameOf(update: AcpUpdate): string {
  const name = update["name"];
  return typeof name === "string" ? name.trim() : "";
}

/// The programmatic tool name: the standard `name` first, then the older
/// `_meta.<provider>.toolName` (e.g. `_meta.claudeCode.toolName = "Bash"`).
/// The provider key varies, so scan the one-level `_meta` object for any
/// `{ toolName }`. "" when absent.
export function toolNameOf(update: AcpUpdate): string {
  const standard = standardToolNameOf(update);
  if (standard) return standard;
  const meta = update["_meta"];
  if (meta && typeof meta === "object") {
    for (const v of Object.values(meta as Record<string, unknown>)) {
      if (v && typeof v === "object") {
        const tn = (v as { toolName?: unknown }).toolName;
        if (typeof tn === "string") return tn;
      }
    }
  }
  return "";
}

// Older/uncompacted events may carry read locations or raw-only results.
// Normalize them to the same details surface as current compact live events.
export function toolInputOf(update: AcpUpdate): unknown {
  const explicit = update["rawInput"] ?? update["input"];
  if (explicit !== undefined) return explicit;
  const locations = update["locations"];
  if (!Array.isArray(locations) || locations.length === 0) return undefined;
  const first = locations[0];
  if (first && typeof first === "object") {
    const path = (first as { path?: unknown }).path;
    if (typeof path === "string") return { path, locations };
  }
  return { locations };
}

export function toolContentOf(update: AcpUpdate): unknown {
  return toolContent(update);
}

export function pushChunk(item: { chunks: ContentChunk[] }, chunk: ContentChunk): void {
  const last = item.chunks[item.chunks.length - 1];
  if (last && last.type === "text" && chunk.type === "text") {
    last.text += chunk.text;
  } else {
    item.chunks.push(chunk);
  }
}

function sameContentChunk(left: ContentChunk, right: ContentChunk): boolean {
  if (left.type !== right.type) return false;
  if (left.type === "text" && right.type === "text") return left.text === right.text;
  if (left.type === "image" && right.type === "image") return left.src === right.src;
  if (left.type === "file" && right.type === "file") return left.name === right.name;
  return false;
}

/** ACP accept-echoes the prompt Matrix already painted. Live image echoes are
 *  externalized to `/api/artifacts/…`; the agent often replays the original
 *  `data:` payload. Those are the same prompt piece, not a second send. */
function isPromptReplayChunk(expected: ContentChunk, actual: ContentChunk): boolean {
  if (expected.type === "image" && actual.type === "image") return true;
  return sameContentChunk(expected, actual);
}

/** Grok ACP accepts a prompt by re-emitting the same `user_message_chunk`s.
 *  Matrix already echoed those blocks. A `lifecycle: busy` between the two
 *  copies resets the coalesce cursor, so the replay must be dropped or it
 *  becomes a second user bubble. Runtime injections keep no `promptOrigin`
 *  until annotated and must not match this path. */
export function isUnoriginatedPromptReplay(
  update: AcpUpdate,
  chunk: ContentChunk,
  lastUser: Extract<RenderItem, { kind: "message" }> | undefined,
  replayOffset: number,
): boolean {
  if (parsePromptOrigin(update.promptOrigin)) return false;
  const text = chunk.type === "text" ? chunk.text : "";
  if (isInternalRuntimePrompt(text)) return false;
  const expected =
    lastUser?.role === "user" && isHumanPrompt(lastUser.origin)
      ? lastUser.chunks[replayOffset]
      : undefined;
  return expected !== undefined && isPromptReplayChunk(expected, chunk);
}

/** One streamed message is one bubble. Only an envelope the reader can see
 *  between two chunks may end it: a permission card, a painted crash or
 *  interruption, the end of the turn. `set_status` pushes a Lifecycle envelope
 *  on every status edge including a repeat of the current one (src/core.rs), and
 *  those land at arbitrary chunk boundaries mid-stream. Splitting on an envelope
 *  that renders nothing breaks one message into two bubbles mid-word. */
export function envelopeEndsMessage(env: Envelope): boolean {
  switch (env.kind) {
    case "update":
    case "permission_resolved":
      return false;
    case "lifecycle":
      return shouldPaintTranscriptLifecycle(env.status);
    case "permission_request":
    case "turn_end":
      return true;
  }
}

/** The row a streamed chunk may extend. A subagent row or Call anchor is out
 *  of band: one that appeared mid-message stays after it, as in the durable
 *  transcript, where the Controller coalesces the message around it. */
export function lastStreamTarget(items: RenderItem[]): RenderItem | undefined {
  for (let index = items.length - 1; index >= 0; index -= 1) {
    const item = items[index];
    if (item?.kind !== "subagent" && item?.kind !== "call") return item;
  }
  return undefined;
}

export interface CallAnchorOrigin {
  kind: "mcp" | "gateway" | "repaired" | "unknown";
  action: string | null;
  operation: string | null;
}

export function callAnchorOrigin(value: unknown): CallAnchorOrigin {
  const origin = value && typeof value === "object" ? (value as Record<string, unknown>) : {};
  const kind = origin["kind"];
  return {
    kind: kind === "mcp" || kind === "gateway" || kind === "repaired" ? kind : "unknown",
    action: typeof origin["action"] === "string" ? origin["action"] : null,
    operation: typeof origin["operation"] === "string" ? origin["operation"] : null,
  };
}

/** Runs preserve the canonical row keys and break on every non-tool item.
 * The view groups only mounted rows, so history recycling still counts each
 * tool independently. */
export function groupToolRuns(items: readonly RenderItem[]): RenderItem[][] {
  const groups: RenderItem[][] = [];
  for (const item of items) {
    const previous = groups.at(-1);
    if (item.kind === "tool" && previous?.[0]?.kind === "tool") previous.push(item);
    else groups.push([item]);
  }
  return groups;
}
