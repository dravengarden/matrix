// How raw streamed text joins the rows of the Controller's transcript.
//
// The Controller stores one streamed message as one row under the sequence of
// its first chunk (components/store/src/persistence/blocks.rs). This device
// folds the same raw events, so it has to follow the same rules: an anchored
// row (a subagent, a Call or a widget) never interrupts a message, every other
// event does. A snapshot row then replaces exactly the chunks it contains.
//
// Which chunks a row contains is decided by sequence and by position in the
// message, never by comparing texts: a reply may really repeat itself.
import { type Envelope, isPureTerminalOutputDelta } from "./protocol";
import { SUBAGENT_UPDATE } from "./subagents";
import { widgetOfNotice } from "./widgets/widgetRows";

export const CALL_ANCHOR_UPDATE = "cowboy_call_anchor";

interface Piece {
  readonly seq: number;
  readonly length: number;
}

interface Stream {
  /** What the row's text is made of, in order. */
  pieces: Piece[];
  /** Characters received of this message from its first chunk on, without a
   * gap, or null when unknown. A snapshot row can already hold more. */
  position: number | null;
  /** The newest chunk accounted for. */
  last: number;
  epoch: number;
  /** The Controller sent this row, so it may hold more than it told. */
  confirmed: boolean;
}

interface Coverage {
  /** Every event up to this sequence is in the timeline already. */
  through: number;
  epoch: number;
  /** A chunk was kept that the snapshot may contain already. Only a snapshot
   * taken after the message ended can tell. */
  uncertain: boolean;
}

const streams = new WeakMap<Envelope, Stream>();
const interrupted = new WeakSet<Envelope>();
const coverage = new WeakMap<readonly Envelope[], Coverage>();
let epoch = 0;

/** A new socket: events can be missing before it, and a restarted Controller
 * can use a sequence again that it had not stored. */
export function beginStreamEpoch(): void {
  epoch += 1;
}

export function streamEpoch(): number {
  return epoch;
}

/** The message a streamed text event belongs to; null for every other event. */
function identityOf(env: Envelope): string | null {
  if (env.kind !== "update" || typeof env.update.content?.text !== "string") return null;
  const kind = env.update.sessionUpdate;
  const id = kind === "agent_message_chunk" || kind === "agent_thought_chunk"
    ? env.update.messageId
    : kind === "compaction_summary_chunk" ? env.update["compactionId"] : undefined;
  return kind === "agent_message_chunk" || kind === "agent_thought_chunk" ||
      kind === "compaction_summary_chunk"
    ? `${kind}\0${typeof id === "string" ? `=${id}` : ""}`
    : null;
}

function isAnchor(env: Envelope): boolean {
  if (env.kind !== "update") return false;
  const update = env.update;
  const id = update.sessionUpdate === SUBAGENT_UPDATE
    ? update["sessionId"]
    : update.sessionUpdate === CALL_ANCHOR_UPDATE
    ? update["callId"]
    : update.sessionUpdate === "notice"
    ? widgetOfNotice(update)?.widgetId
    : undefined;
  return typeof id === "string" && id !== "";
}

/** Whether this event ends the message being streamed. */
export function endsStream(env: Envelope): boolean {
  if (identityOf(env) !== null || isAnchor(env)) return false;
  return env.kind !== "update" || (env.update.sessionUpdate !== "usage_update" &&
    env.update.sessionUpdate !== "session_info_update" && !isPureTerminalOutputDelta(env.update));
}

export function streamedText(env: Envelope): string {
  return env.kind === "update" ? env.update.content?.text ?? "" : "";
}

function withText(env: Envelope, text: string): Envelope {
  if (env.kind !== "update" || !env.update.content) return env;
  return { ...env, update: { ...env.update, content: { ...env.update.content, text } } };
}

function lastRowIndex(events: readonly Envelope[]): number {
  let index = events.length - 1;
  while (index >= 0 && isAnchor(events[index]!)) index -= 1;
  return index;
}

function streamOf(row: Envelope): Stream {
  let stream = streams.get(row);
  if (stream === undefined) {
    stream = {
      pieces: [{ seq: row.seq, length: streamedText(row).length }],
      position: null, last: row.seq, epoch, confirmed: false,
    };
    streams.set(row, stream);
  }
  return stream;
}

/** Remember the first chunk of a message that arrived live. */
export function startStream(env: Envelope): void {
  if (identityOf(env) === null) return;
  streams.delete(env);
  interrupted.delete(env);
  streamOf(env).position = streamedText(env).length;
}

/** The row this chunk continues, or -1. */
export function openStreamIndex(events: readonly Envelope[], env: Envelope): number {
  const identity = identityOf(env);
  if (identity === null) return -1;
  const index = lastRowIndex(events);
  const row = events[index];
  return row !== undefined && row.seq < env.seq && identityOf(row) === identity &&
      !interrupted.has(row)
    ? index
    : -1;
}

/** An event that adds no row can still end the message, as the update of an
 * older tool call does. */
export function interruptStream(events: readonly Envelope[]): void {
  const row = events[lastRowIndex(events)];
  if (row !== undefined && identityOf(row) !== null) interrupted.add(row);
}

/** Whether the last snapshot already contains this event. */
export function isCovered(events: readonly Envelope[], seq: number): boolean {
  const known = coverage.get(events);
  return known !== undefined && known.epoch === epoch && seq <= known.through;
}

/** Count a chunk that a snapshot contains, so that the next one keeps its
 * place in the message. */
export function skipChunk(events: readonly Envelope[], env: Envelope): void {
  const row = events[openStreamIndex(events, env)];
  const stream = row === undefined ? undefined : streams.get(row);
  if (stream === undefined || stream.position === null) return;
  stream.position = env.seq > stream.last ? stream.position + streamedText(env).length : null;
  stream.last = Math.max(stream.last, env.seq);
}

/** Join one live chunk to its row. Returns the same row when the row holds
 * the chunk already. */
export function joinChunk(row: Envelope, env: Envelope): { row: Envelope; uncertain: boolean } {
  const stream = streamOf(row);
  if (env.seq <= stream.last && stream.pieces.some((piece) => piece.seq === env.seq)) {
    return { row, uncertain: false };
  }
  const text = streamedText(row);
  const added = streamedText(env);
  if (stream.epoch !== epoch) {
    stream.epoch = epoch;
    stream.position = null;
  }
  const start = stream.position;
  if (start !== null) stream.position = start + added.length;
  const late = env.seq < stream.last;
  stream.last = Math.max(stream.last, env.seq);
  if (start !== null && start + added.length <= text.length && start < text.length) {
    return { row, uncertain: false };
  }
  const piece = { seq: env.seq, length: added.length };
  let at = stream.pieces.length;
  let offset = text.length;
  while (late && at > 1 && stream.pieces[at - 1]!.seq > env.seq) {
    at -= 1;
    offset -= stream.pieces[at]!.length;
  }
  stream.pieces.splice(at, 0, piece);
  const next = withText(row, text.slice(0, offset) + added + text.slice(offset));
  streams.set(next, stream);
  return { row: next, uncertain: start === null && stream.confirmed };
}

/** Keep what is known about a timeline when a new array replaces it. */
export function carryCoverage(next: readonly Envelope[], previous: readonly Envelope[]): void {
  const known = coverage.get(previous);
  if (known !== undefined && !coverage.has(next)) coverage.set(next, known);
}

export function markUncertain(events: readonly Envelope[]): void {
  const known = coverage.get(events);
  if (known !== undefined) coverage.set(events, { ...known, uncertain: true });
}

/** True once per doubt: the message ended, so a new snapshot settles it. */
export function takeUncertain(events: readonly Envelope[]): boolean {
  const known = coverage.get(events);
  if (known?.uncertain !== true) return false;
  known.uncertain = false;
  return known.epoch === epoch;
}

/** The part of a text row that arrived after `through`, as a row of its own.
 * Null when the snapshot contains the whole row. */
function restAfter(row: Envelope, through: number): Envelope | null {
  const stream = streamOf(row);
  let offset = 0;
  const kept: Piece[] = [];
  let text = "";
  for (const piece of stream.pieces) {
    if (piece.seq > through) {
      kept.push(piece);
      text += streamedText(row).slice(offset, offset + piece.length);
    }
    offset += piece.length;
  }
  const first = kept[0];
  if (first === undefined) return null;
  if (kept.length === stream.pieces.length) return row;
  const { cmid: _cmid, ...rest } = withText(row, text);
  const next = { ...rest, seq: first.seq } as Envelope;
  streams.set(next, { ...stream, pieces: kept, position: null });
  if (interrupted.has(row)) interrupted.add(next);
  return next;
}

function join(open: Envelope, rest: Envelope): Envelope {
  const base = streamOf(open);
  const tail = streamOf(rest);
  const next = withText(open, streamedText(open) + streamedText(rest));
  streams.set(next, {
    pieces: [...base.pieces, ...tail.pieces],
    position: null, last: Math.max(base.last, tail.last), epoch, confirmed: true,
  });
  if (interrupted.has(rest)) interrupted.add(next);
  return next;
}

/** The open row of a snapshot against the same row on this device. */
function settleOpenRow(
  held: Envelope,
  row: Envelope,
): { row: Envelope; settled: boolean } {
  const stream = streamOf(held);
  const heldText = streamedText(held);
  const text = streamedText(row);
  const [longer, shorter] = heldText.length > text.length ? [heldText, text] : [text, heldText];
  // Both start with the same chunk and only grow. Without a gap, the longer
  // one holds the shorter one; a difference means that this device missed
  // something after all.
  if (stream.position === null || stream.epoch !== epoch || !longer.startsWith(shorter)) {
    return { row, settled: false };
  }
  if (longer === heldText && heldText !== text) {
    stream.confirmed = true;
    return { row: held, settled: true };
  }
  streams.set(row, {
    pieces: [{ seq: row.seq, length: text.length }],
    position: stream.position, last: stream.last, epoch, confirmed: true,
  });
  if (interrupted.has(held)) interrupted.add(row);
  return { row, settled: true };
}

/** Whether a row stays as it is when an ordinary page brings the same row. A
 * page can be older than what this device received since. */
export function keepsOverPage(held: Envelope, row: Envelope): boolean {
  const identity = identityOf(held);
  const stream = streams.get(held);
  if (identity === null || identity !== identityOf(row) || stream === undefined) return false;
  const result = settleOpenRow(held, row);
  if (result.settled) return result.row === held;
  if (!stream.confirmed) return false;
  if (streamedText(held).length > streamedText(row).length) return streamedText(held).startsWith(streamedText(row));
  streams.set(row, { ...streamOf(row), last: Math.max(row.seq, stream.last), confirmed: true });
  return false;
}

/** Whether a message continues behind an anchored row. The Controller never
 * stores that, and releases before December 2026 cached it with text doubled. */
export function splitsMessage(events: readonly Envelope[]): boolean {
  let previous: string | null = null;
  let anchored = false;
  for (const event of events) {
    if (isAnchor(event)) {
      anchored = true;
      continue;
    }
    const identity = identityOf(event);
    if (anchored && identity !== null && identity === previous) return true;
    previous = identity;
    anchored = false;
  }
  return false;
}

/** Whether a snapshot is older than one this timeline already holds. */
export function isOlderSnapshot(events: readonly Envelope[], through: number): boolean {
  return isCovered(events, through + 1);
}

/** Fold a snapshot of the Controller's newest rows over this device's rows.
 * `through` is a sequence whose events the snapshot surely contains; it can
 * contain a few later chunks as well. */
export function foldSnapshot(
  existing: readonly Envelope[],
  snapshot: readonly Envelope[],
  through: number,
  preferExisting: (held: Envelope, row: Envelope) => boolean,
): Envelope[] {
  const first = snapshot[0]!.seq;
  const open = snapshot[lastRowIndex(snapshot)];
  const openIdentity = open === undefined ? null : identityOf(open);
  const rows = new Map(snapshot.map((row) => [row.seq, row]));
  let settled = false;
  let regrouped = false;
  for (const held of existing) {
    const row = rows.get(held.seq);
    const identity = identityOf(held);
    const text = identity !== null ||
      (held.kind === "update" && held.update.sessionUpdate === "user_message_chunk");
    if (held.seq < first || !text) {
      if (row === undefined || preferExisting(held, row)) rows.set(held.seq, held);
      continue;
    }
    if (row !== undefined && row === open && identity !== null && identity === openIdentity) {
      const result = settleOpenRow(held, row);
      rows.set(row.seq, result.row);
      settled = result.settled;
      if (settled) continue;
    }
    // The snapshot holds every earlier chunk of this row, under this sequence
    // or folded into the row before it.
    if (row === undefined && identity === openIdentity) regrouped = true;
    const rest = restAfter(held, through);
    if (rest !== null && (rest.seq !== held.seq || row === undefined)) rows.set(rest.seq, rest);
  }
  const merged = [...rows.values()].sort((left, right) => left.seq - right.seq);
  let uncertain = false;
  let index = open === undefined ? -1 : merged.findIndex((row) => row.seq === open.seq);
  if (index >= 0 && openIdentity !== null) {
    const at = index;
    streamOf(merged[at]!).confirmed = true;
    while (!interrupted.has(merged[at]!)) {
      index = at + 1;
      while (index < merged.length && isAnchor(merged[index]!)) index += 1;
      const next = merged[index];
      if (next === undefined || identityOf(next) !== openIdentity) break;
      merged[at] = join(merged[at]!, next);
      merged.splice(index, 1);
      uncertain = true;
    }
    if (regrouped) streamOf(merged[at]!).position = null;
  }
  coverage.set(merged, { through, epoch, uncertain });
  return merged;
}
