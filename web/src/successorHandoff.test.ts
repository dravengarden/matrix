import { afterEach, beforeEach, expect, test } from "bun:test";
import { clearLineageCache, type LineageHop, setCachedAncestorSegment } from "./ancestorHistory";
import type { Envelope, SessionMeta } from "./protocol";
import { seedCreatedSession } from "./store";
import { handle } from "./store/inbound";
import { rt } from "./store/state";
import { admitSuccessor, hasInheritedHistory, inheritedLineage } from "./successorHandoff";
import { type LoadedAncestorSegment, reconcileSegments } from "./useSessionLineage";

const event = (seq: number): Envelope => ({
  session_id: "src",
  seq,
  kind: "update",
  update: {
    sessionUpdate: "agent_message_chunk",
    messageId: `m${seq}`,
    content: { type: "text", text: `row ${seq}` },
  },
});
const meta = (id: string, extra: Partial<SessionMeta> = {}): SessionMeta =>
  ({ id, title: id, provider: "example", status: "running", cwd: "/w", ...extra }) as SessionMeta;

function showSource(
  seqs: number[],
  paging: { reachedStart: boolean; beforeSeq: number | null },
  extra: Partial<SessionMeta> = {},
): void {
  seedCreatedSession(meta("src", extra));
  rt.state = {
    ...rt.state,
    timelines: new Map(rt.state.timelines).set("src", seqs.map(event)),
    pagination: new Map(rt.state.pagination).set("src", { ...paging, loadingOlder: false }),
  };
}

const hop = (extra: Partial<LineageHop> = {}): LineageHop => ({
  depth: 1,
  session_id: "src",
  child_session_id: "child",
  kind: "replace",
  before_seq: 5,
  title: "src",
  provider: "example",
  parent_state: "trashed",
  history_state: "live",
  edge_version: 1,
  segment_id: null,
  created_at_ms: 0,
  ...extra,
});
const segment = (seqs: number[], extra: Partial<LoadedAncestorSegment> = {}) => ({
  hop: hop(),
  events: seqs.map(event),
  nextBeforeSeq: null,
  reachedStart: true,
  isSealed: true,
  loading: false,
  error: "",
  inherited: null,
  ...extra,
});
const seqsOf = (events: readonly Envelope[] | undefined) => events?.map((item) => item.seq);

let restore = (): void => {};
beforeEach(() => {
  const { state, presentedState, rawSessions, openedSessionId } = rt;
  restore = () => Object.assign(rt, { state, presentedState, rawSessions, openedSessionId });
});
afterEach(() => {
  clearLineageCache();
  restore();
});

test("a Replace successor starts with the source's own loaded run, not its older checkpoints", () => {
  showSource([2, 10, 11, 12], { reachedStart: false, beforeSeq: 10 });
  admitSuccessor(meta("child", { continued_from: "src" }), { sourceTrashed: true });
  const inherited = inheritedLineage("child");
  expect(seqsOf(inherited?.segment.events)).toEqual([10, 11, 12]);
  expect(inherited?.segment.nextBeforeSeq).toBe(10);
  expect(inherited?.segment.isSealed).toBe(false);
  expect(inherited?.lineage.hops[0]).toMatchObject({
    session_id: "src",
    kind: "replace",
    before_seq: 13,
    parent_state: "trashed",
  });
});

test("a fork from an earlier turn never inherits rows past its cutoff", () => {
  showSource([1, 2, 3, 4], { reachedStart: true, beforeSeq: null });
  admitSuccessor(meta("child", { forked_from: "src" }), { beforeSeq: 3 });
  expect(seqsOf(inheritedLineage("child")?.segment.events)).toEqual([1, 2]);
  expect(inheritedLineage("child")?.lineage.hops[0]?.before_seq).toBe(3);
});

test("a fork of a busy source waits for the Controller's cutoff", () => {
  showSource([1, 2], { reachedStart: true, beforeSeq: null }, { status: "busy" });
  admitSuccessor(meta("child", { forked_from: "src" }), {});
  expect(hasInheritedHistory("child")).toBe(false);
});

test("the inherited copy is taken once, so releasing the source cannot shrink it", () => {
  showSource([1, 2, 3], { reachedStart: true, beforeSeq: null });
  admitSuccessor(meta("child", { continued_from: "src" }), {});
  expect(hasInheritedHistory("child")).toBe(true);
  rt.state = { ...rt.state, timelines: new Map() };
  expect(seqsOf(inheritedLineage("child")?.segment.events)).toEqual([1, 2, 3]);
  clearLineageCache("child");
  expect(hasInheritedHistory("child")).toBe(false);
});

test("the first message is shown once under the send's own client message id", () => {
  showSource([1], { reachedStart: true, beforeSeq: null });
  const message = { operation: "op", text: "go on", content: [{ type: "text", text: "go on" }] };
  const child = meta("child", { continued_from: "src" });
  admitSuccessor(child, { message });
  admitSuccessor(child, { message });
  const rows = rt.state.optimisticMessages.get("child") ?? [];
  expect(rows.map((row) => [row.cmid, row.text, row.status])).toEqual([
    ["context-op", "go on", undefined],
  ]);
  // An echo already in the successor's timeline needs no bubble.
  rt.state = {
    ...rt.state,
    optimisticMessages: new Map(),
    timelines: new Map([["child", [{ ...event(1), session_id: "child", cmid: "context-op" }]]]),
  };
  admitSuccessor(child, { message });
  expect(rt.state.optimisticMessages.has("child")).toBe(false);
});

test("a continuation's first broadcast prepares it only while its source is open", () => {
  showSource([1, 2], { reachedStart: true, beforeSeq: null });
  handle({ type: "session_updated", session: meta("other", { continued_from: "src" }) });
  expect(hasInheritedHistory("other")).toBe(false);
  rt.openedSessionId = "src";
  handle({ type: "session_updated", session: meta("child", { continued_from: "src" }) });
  expect(hasInheritedHistory("child")).toBe(true);
});

test("a lineage response keeps rows on screen and only cuts at the authoritative cutoff", () => {
  const shown = segment([1, 2, 3, 4, 5], {
    isSealed: false,
    nextBeforeSeq: 6,
    hop: hop({ before_seq: 6 }),
    inherited: { nextBeforeSeq: null },
  });
  const [next] = reconcileSegments("child", [shown], [hop({ before_seq: 5 })]);
  expect(seqsOf(next?.events)).toEqual([1, 2, 3, 4]);
  expect(next?.nextBeforeSeq).toBe(5);
  expect(next?.loading).toBe(false);
  const sealed = segment([1, 2]);
  const [same] = reconcileSegments("child", [sealed], [hop()]);
  expect(same?.events).toBe(sealed.events);
});

test("a refresh keeps every loaded ancestor and reloads only a changed edge", () => {
  const near = segment([1, 2]);
  const far = segment([7], { hop: hop({ depth: 2, session_id: "root", before_seq: 8 }) });
  const hops = [near.hop, far.hop];
  expect(reconcileSegments("child", [far, near], hops).map((item) => item.hop.session_id)).toEqual([
    "root",
    "src",
  ]);
  const changed = [hop({ edge_version: 2 }), far.hop];
  const next = reconcileSegments("child", [far, near], changed);
  expect(next).toHaveLength(1);
  expect(next[0]).toMatchObject({ events: [], loading: true });
  setCachedAncestorSegment("child", "src", 2, {
    events: [event(1)],
    nextBeforeSeq: null,
    reachedStart: true,
    isSealed: true,
  });
  expect(seqsOf(reconcileSegments("child", [near], changed)[0]?.events)).toEqual([1]);
  expect(reconcileSegments("child", [near], [])).toEqual([]);
});
