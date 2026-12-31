import {
  chunkOf,
  type ContentChunk,
  DERIVE_CACHE,
  forgetTimelineParent,
  pushThoughtText,
  sameRenderItem,
  streamingParent,
  type RenderItem,
  thoughtSectionsOf,
} from "./deriveChunks";
import type { Envelope } from "./protocol";

export interface StreamCursor {
  kind: "message" | "thought";
  role: "assistant" | "user";
  messageId?: string;
}

interface StreamEnd {
  cursor: StreamCursor | null;
  // The unfiltered tail matters when an empty thought hasn't painted yet.
  lastKey: string | undefined;
  visible: boolean;
}

const ends = new WeakMap<Envelope[], StreamEnd>();

export function rememberStreamEnd(
  timeline: Envelope[],
  cursor: StreamCursor | null,
  items: RenderItem[],
): void {
  const last = items.at(-1);
  ends.set(timeline, { cursor, lastKey: last?.key, visible: !!last && visibleRow(last) });
}

export function assistantMessage(
  seq: number,
  chunk: ContentChunk,
  messageId: string | undefined,
): RenderItem {
  return {
    kind: "message",
    role: "assistant",
    chunks: [chunk],
    key: String(seq),
    lastSeq: seq,
    origin: undefined,
    ...(messageId ? { messageId } : {}),
  };
}

/** Agents can emit a lone newline as a whole message; it must not paint an empty card. */
export function visibleRow(item: RenderItem): boolean {
  if (item.kind === "thought") return item.sections.some((section) => section.trim() !== "");
  if (item.kind !== "message" || item.role !== "assistant") return true;
  return item.chunks.some((chunk) => chunk.type !== "text" || chunk.text.trim() !== "");
}

// A joined session preserves raw positions for overlapping reconnects.
// Only extend a visible, text-only last row. Never mutate the cached render.
function extendRow(timeline: Envelope[], start: number, last: RenderItem | undefined): RenderItem | undefined {
  if (last?.kind !== "thought" && last?.kind !== "message") return undefined;
  const text = last.kind === "message" ? last.chunks[0] : undefined;
  if (last.kind === "message" &&
      (last.role !== "assistant" || last.chunks.length !== 1 || text?.type !== "text")) return undefined;
  const sections = last.kind === "thought" ? [...last.sections] : [];
  let answer = text?.type === "text" ? text.text : "";
  let lastSeq = 0;
  for (let i = start; i < timeline.length; i++) {
    const event = timeline[i];
    if (event?.kind !== "update") return undefined;
    const update = event.update;
    const chunk = chunkOf(update);
    if (chunk?.type !== "text") return undefined;
    if (last.kind === "thought") {
      if (update.sessionUpdate !== "agent_thought_chunk") return undefined;
      pushThoughtText({ sections }, chunk.text);
    } else {
      if (update.sessionUpdate !== "agent_message_chunk" || update.messageId !== last.messageId) return undefined;
      answer += chunk.text;
      lastSeq = event.seq;
    }
  }
  return last.kind === "thought"
    ? { ...last, sections }
    : { ...last, chunks: [{ type: "text", text: answer }], lastSeq };
}

export function deriveStreaming(timeline: Envelope[]): RenderItem[] | undefined {
  const base = streamingParent(timeline);
  if (!base) return undefined;
  const previous = DERIVE_CACHE.get(base);
  const end = ends.get(base);
  const tail = timeline.at(-1);
  if (!previous || !end || tail?.kind !== "update") return undefined;

  const thought = tail.update.sessionUpdate === "agent_thought_chunk";
  const id = tail.update.messageId;
  const messageId = typeof id === "string" ? id : undefined;
  let count = previous.length;
  if (timeline.length === base.length) {
    // The canonical envelope must own the entire row. A message joined
    // across lifecycle frames, images or out-of-band anchors needs the full fold.
    if (end.lastKey !== String(tail.seq)) return undefined;
    if (end.visible) count--;
  } else {
    // Never skip the middle of a batch that changes rows.
    const cursor = end.cursor;
    if (
      thought
        ? cursor?.kind === "thought"
        : cursor?.kind === "message" &&
          cursor.role === "assistant" &&
          cursor.messageId === messageId
    ) {
      const last = previous.at(-1);
      if (!end.visible || last?.key !== end.lastKey || !tail.session_id.startsWith("n-")) return undefined;
      const extended = extendRow(timeline, base.length, last);
      if (!extended) return undefined;
      const result = previous.slice(0, -1);
      result.push(extended);
      ends.set(timeline, end);
      forgetTimelineParent(timeline);
      DERIVE_CACHE.set(timeline, result);
      return result;
    } else if (timeline.length !== base.length + 1) return undefined;
  }

  // Reparse the canonical text, not the delta. Attachment tokens, whitespace
  // and thought separators may straddle any two deliveries.
  const chunk = chunkOf(tail.update);
  if (chunk?.type !== "text") return undefined;
  const row: RenderItem = thought
    ? { kind: "thought", key: String(tail.seq), sections: thoughtSectionsOf(chunk.text) }
    : assistantMessage(tail.seq, chunk, messageId);
  const result = previous.slice(0, count);
  const visible = visibleRow(row);
  if (visible) {
    const prior = previous[count];
    result.push(prior && sameRenderItem(prior, row) ? prior : row);
  }
  ends.set(timeline, {
    cursor: {
      kind: thought ? "thought" : "message",
      role: "assistant",
      ...(messageId ? { messageId } : {}),
    },
    lastKey: row.key,
    visible,
  });
  forgetTimelineParent(timeline);
  DERIVE_CACHE.set(timeline, result);
  return result;
}
