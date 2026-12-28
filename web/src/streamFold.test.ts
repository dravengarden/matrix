import { beforeEach, test } from "bun:test";
import { assert, assertEquals } from "../../tools/test-assert.ts";
import { derive } from "./derive";
import type { AcpUpdate, Envelope } from "./protocol";
import { decodeReplicaTail } from "./replica";
import { applyEnvelope, mergeEvents, mergeSnapshot } from "./storeTimeline";
import { beginStreamEpoch, CALL_ANCHOR_UPDATE, endsStream, takeUncertain } from "./streamFold";
import { SUBAGENT_UPDATE } from "./subagents";

const S = "s";
type Kind = "agent_message_chunk" | "agent_thought_chunk" | "compaction_summary_chunk";

const event = (seq: number, update: AcpUpdate): Envelope => ({ session_id: S, seq, kind: "update", update });
const chunk = (seq: number, text: string, id = "m", kind: Kind = "agent_message_chunk"): Envelope =>
  event(seq, {
    sessionUpdate: kind,
    content: { type: "text", text },
    ...(kind === "compaction_summary_chunk" ? { compactionId: id } : { messageId: id }),
  });
const child = (seq: number, id = "child"): Envelope =>
  event(seq, { sessionUpdate: SUBAGENT_UPDATE, sessionId: id, revision: seq, state: "running", observedSeq: seq });
const call = (seq: number): Envelope =>
  event(seq, { sessionUpdate: CALL_ANCHOR_UPDATE, callId: `call-${seq}`, requestId: "r" });
const widget = (seq: number): Envelope =>
  event(seq, {
    sessionUpdate: "notice", title: "Widget",
    _cowboy: { widget: { widgetId: "w", stateVersion: seq, revision: 1, handle: "h", document: {} } },
  });
const lifecycle = (seq: number): Envelope => ({ session_id: S, seq, kind: "lifecycle", status: "running", detail: null });
const tool = (seq: number): Envelope =>
  event(seq, { sessionUpdate: "tool_call", toolCallId: "t", title: "t", status: "in_progress" });
const toolUpdate = (seq: number): Envelope =>
  event(seq, { sessionUpdate: "tool_call_update", toolCallId: "t", status: "in_progress" });

const isText = (env: Envelope): boolean => env.kind === "update" && env.update.sessionUpdate.endsWith("_chunk");
const identity = (env: Envelope): string =>
  env.kind === "update"
    ? `${env.update.sessionUpdate}:${String(env.update.messageId ?? env.update["compactionId"])}`
    : "";
const textOf = (env: Envelope): string => env.kind === "update" ? env.update.content?.text ?? "" : "";

/** The Controller's rows after these raw events (persistence/blocks.rs). */
function controller(raw: readonly Envelope[]): Envelope[] {
  const rows: Envelope[] = [];
  const anchors = new Map<string, number>();
  let open: number | null = null;
  for (const env of raw) {
    if (isText(env)) {
      const row = open === null ? undefined : rows[open];
      if (open !== null && row?.kind === "update" && identity(row) === identity(env)) {
        rows[open] = {
          ...row,
          update: { ...row.update, content: { type: "text", text: textOf(row) + textOf(env) } },
        };
      } else open = rows.push(env) - 1;
      continue;
    }
    const kind = env.kind === "update" ? env.update.sessionUpdate : "";
    if (kind === SUBAGENT_UPDATE || kind === CALL_ANCHOR_UPDATE || kind === "notice") {
      const key = kind + (env.kind === "update" ? String(env.update["sessionId"] ?? env.update["callId"] ?? "w") : "");
      const at = anchors.get(key);
      if (at === undefined) anchors.set(key, rows.push(env) - 1);
      else rows[at] = { ...env, seq: rows[at]!.seq };
      continue;
    }
    open = null;
    const known = kind === "tool_call_update" ? rows.findIndex((row) => row.kind === "update" && row.update.sessionUpdate === "tool_call") : -1;
    if (known < 0) rows.push(env);
  }
  return rows;
}

class Device {
  timelines = new Map<string, Envelope[]>();
  live(...events: Envelope[]): this {
    for (const env of structuredClone(events)) this.timelines = applyEnvelope(this.timelines, env);
    return this;
  }
  /** A read of the Controller after `seen`, whose watermark is `through`. */
  read(seen: readonly Envelope[], through = seen.at(-1)?.seq ?? 0, tail = 200): this {
    this.timelines = mergeSnapshot(this.timelines, S, structuredClone(controller(seen).slice(-tail)), through);
    return this;
  }
  get rows(): Envelope[] {
    return this.timelines.get(S) ?? [];
  }
  /** The bubbles the reader sees. */
  texts(kind: "message" | "thought" | "compaction" = "message"): string[] {
    return derive(this.rows).flatMap((item) => {
      if (item.kind !== kind) return [];
      if (item.kind === "message") return [item.chunks.map((part) => part.type === "text" ? part.text : "").join("")];
      if (item.kind === "thought") return [item.sections.join("")];
      return item.kind === "compaction" ? [item.summary] : [];
    });
  }
}

beforeEach(() => beginStreamEpoch());

const parts = ["界", "面 one", " 👩‍💻", " two", " two", "。"];
const reply = parts.join("");
const anchorKinds = { subagent: (seq: number) => child(seq), call, widget };

for (const [name, anchor] of Object.entries(anchorKinds)) {
  for (const [view, kind] of [
    ["message", "agent_message_chunk"], ["thought", "agent_thought_chunk"], ["compaction", "compaction_summary_chunk"],
  ] as const) {
    test(`a snapshot does not double a ${view} that a ${name} row arrived in after its first chunk`, () => {
      const raw = [
        chunk(10, parts[0]!, "m", kind), anchor(11),
        ...parts.slice(1).map((text, index) => chunk(12 + index, text, "m", kind)),
      ];
      const device = new Device().live(...raw);
      assertEquals(device.texts(view), [reply]);
      device.read(raw);
      assertEquals(device.texts(view), [reply]);
      device.read([...raw, lifecycle(40)]);
      assertEquals(device.texts(view), [reply]);
    });
  }
}

test("a snapshot repairs a message that an earlier merge doubled", () => {
  const raw = [chunk(10, "a"), child(11), chunk(12, "bc")];
  const device = new Device();
  device.timelines.set(S, [chunk(10, "abc"), child(11), chunk(12, "bc")]);
  device.read(raw);
  assertEquals(device.texts(), ["abc"]);
});

test("events that a snapshot overtook do not come twice", () => {
  const raw = parts.map((text, index) => chunk(10 + index, text));
  const device = new Device().read(raw).live(...raw);
  assertEquals(device.texts(), [reply]);
});

test("chunks later than the watermark are placed by position when the start is known", () => {
  const raw = parts.map((text, index) => chunk(10 + index, text));
  for (let received = 1; received <= raw.length; received += 1) {
    for (let seen = 1; seen <= raw.length; seen += 1) {
      for (let through = 1; through <= seen; through += 1) {
        beginStreamEpoch();
        const device = new Device().live(...raw.slice(0, received));
        device.read(raw.slice(0, seen), raw[through - 1]!.seq);
        device.live(...raw.slice(received));
        assertEquals(device.texts(), [reply], `${received}/${seen}/${through}`);
      }
    }
  }
});

test("a reconnect in the middle of a message loses and repeats nothing", () => {
  const raw = parts.map((text, index) => chunk(10 + index, text));
  const device = new Device().live(...raw.slice(0, 2));
  beginStreamEpoch();
  // Chunk 12 was missed; 13 arrived on the new socket before the read.
  device.live(raw[3]!);
  device.read(raw.slice(0, 4));
  assertEquals(device.texts(), [parts.slice(0, 4).join("")]);
  device.live(...raw.slice(4));
  assertEquals(device.texts(), [reply]);
});

test("a chunk the snapshot may hold is kept, and a read after the message settles it", () => {
  const raw = parts.map((text, index) => chunk(10 + index, text));
  // The watermark is 11, but the rows were read after 13.
  const device = new Device().live(raw[3]!, raw[4]!).read(raw.slice(0, 4), 11);
  assert(device.texts()[0]!.length >= parts.slice(0, 5).join("").length, "nothing is lost");
  device.live(raw[5]!);
  const end = lifecycle(16);
  device.live(end);
  assert(endsStream(end));
  assert(takeUncertain(device.rows), "one more read is due");
  assert(!takeUncertain(device.rows), "only one");
  device.read([...raw, end]);
  assertEquals(device.texts(), [reply]);
  assert(!takeUncertain(device.rows));
});

test("a replayed finished message changes nothing", () => {
  const raw = [...parts.map((text, index) => chunk(10 + index, text)), lifecycle(20)];
  const device = new Device().live(...raw).read(raw).live(...raw).read(raw);
  assertEquals(device.texts(), [reply]);
});

test("equal texts of different messages, and equal chunks of one message, all stay", () => {
  const raw = [chunk(10, "ok", "a"), child(11), chunk(12, "ok", "b"), chunk(13, "ok", "b"), chunk(14, "ok", "b")];
  const device = new Device().live(...raw);
  assertEquals(device.texts(), ["ok", "okokok"]);
  device.read(raw);
  assertEquals(device.texts(), ["ok", "okokok"]);
  assertEquals(new Device().read(raw).live(...raw).texts(), ["ok", "okokok"]);
  device.read(raw.slice(0, 3)).live(chunk(15, "ok", "b"));
  assertEquals(device.texts(), ["ok", "okokokok"]);
});

test("a restarted Controller may use a sequence again", () => {
  const device = new Device().read([chunk(10, "old"), lifecycle(20)]);
  beginStreamEpoch();
  device.live(chunk(15, "new", "n"));
  assertEquals(device.texts(), ["old", "new"]);
});

test("the update of an older tool call ends the message as it does on the Controller", () => {
  const raw = [tool(9), chunk(10, "one"), toolUpdate(11), chunk(12, " two"), chunk(13, " three")];
  const device = new Device().live(...raw);
  assertEquals(device.texts(), ["one two three"]);
  assertEquals(device.rows.map((row) => row.seq), controller(raw).map((row) => row.seq));
  // This read ended before the last chunk.
  device.read(raw.slice(0, 4));
  assertEquals(device.texts(), ["one two three"]);
});

test("an older page does not shorten a row that the Controller sent since", () => {
  const raw = [chunk(10, "a"), chunk(11, "b"), chunk(12, "c")];
  const device = new Device().read(raw.slice(0, 2));
  device.timelines = mergeEvents(device.timelines, S, controller(raw.slice(0, 1)));
  device.live(raw[2]!);
  assertEquals(device.texts(), ["abc"]);
});

test("a cached tail that splits a message around an anchored row is not painted", () => {
  const tail = (events: Envelope[]) => decodeReplicaTail({ receivedAt: 1, lastSeq: 12, reachedStart: true, events });
  assertEquals(tail([chunk(10, "abc"), child(11), chunk(12, "bc")]), null);
  assert(tail([chunk(10, "abc"), child(11), chunk(12, "bc", "other")]));
});

test("no order of reads, reconnects and rows loses text, and the last read is exact", () => {
  let state = 7;
  const random = (limit: number): number => {
    state = (state * 1103515245 + 12345) % 2147483648;
    return Math.floor((state / 2147483648) * limit);
  };
  for (let round = 0; round < 3000; round += 1) {
    beginStreamEpoch();
    const raw: Envelope[] = [tool(1)];
    let message = 0;
    for (let seq = 2; seq < 26; seq += 1) {
      const pick = random(12);
      if (pick === 0) raw.push(child(seq, `c${random(2)}`));
      else if (pick === 1) raw.push(widget(seq));
      else if (pick === 2) raw.push(toolUpdate(seq));
      else if (pick === 3) raw.push(lifecycle(seq));
      else {
        if (pick === 4) message += 1;
        raw.push(chunk(seq, ["ha", "界", "a", "👍"][random(4)]!, `m${message}`));
      }
    }
    const device = new Device();
    let received = random(8);
    if (received > 0) device.live(...raw.slice(0, received));
    let seen = received;
    while (received < raw.length) {
      const pick = random(8);
      if (pick === 0) {
        // Everything up to the new connection is lost to the socket; the next
        // read brings it back before it can matter.
        beginStreamEpoch();
        received = Math.min(raw.length, received + random(4));
        seen = Math.max(seen, received);
        if (seen > 0) device.read(raw.slice(0, seen), raw[Math.max(0, received - 1)]!.seq);
      } else if (pick === 1) {
        // A read may be ahead of the socket, and its watermark behind its rows.
        const through = Math.max(1, Math.min(raw.length, Math.max(seen, received) + random(3)));
        seen = Math.min(raw.length, through + random(3));
        device.read(raw.slice(0, seen), raw[through - 1]!.seq);
      } else device.live(raw[received++]!);
      const have = device.texts().join("").length;
      const sent = raw.slice(0, received).filter(isText).map(textOf).join("").length;
      assert(have >= sent, `round ${round}: text lost`);
    }
    device.read(raw);
    // Only the text: a later widget snapshot can also split a live bubble.
    assertEquals(device.texts().join(""), raw.filter(isText).map(textOf).join(""), `round ${round}`);
  }
});

test("joined adapter replays overlapping raw windows after two cuts exactly once", () => {
  const id = "n-stream";
  const rows = Array.from({ length: 700 }, (_, i) => ({
    ...chunk(i + 1, i % 7 ? String(i) + " " : "again "), session_id: id,
  }));
  let timeline = new Map<string, Envelope[]>();
  for (const [start, end] of [[0, 211], [230, 510], [529, 700]] as const) {
    for (const row of rows.slice(start, end)) timeline = applyEnvelope(timeline, row);
    if (end === 700) break;
    beginStreamEpoch();
    timeline = mergeSnapshot(timeline, id, rows.slice(end - 109, end + 19));
    timeline = mergeEvents(timeline, id, rows.slice(end - 200, end - 109));
  }
  assertEquals(timeline.get(id)?.map(textOf).join(""), rows.map(textOf).join(""));
});
