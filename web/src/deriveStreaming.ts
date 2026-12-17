import {
  chunkOf,
  type ContentChunk,
  DERIVE_CACHE,
  forgetTimelineParent,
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
    // An append is independent only when the coalescing cursor cannot join it.
    const cursor = end.cursor;
    if (
      thought
        ? cursor?.kind === "thought"
        : cursor?.kind === "message" &&
          cursor.role === "assistant" &&
          cursor.messageId === messageId
    )
      return undefined;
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
