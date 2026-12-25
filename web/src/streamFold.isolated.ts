// One reply through the real store: streamed, interrupted by a subagent row,
// read again over a new socket. Run by storeConnection.isolated.ts.
import { assertEquals } from "../../tools/test-assert.ts";
import type { Envelope } from "./protocol.ts";
import { SUBAGENT_UPDATE } from "./subagents.ts";
import { FakeSocket, settle, until } from "./storeConnection.fixture.ts";

const globals = globalThis as Record<string, unknown>;

export async function runSplitReply(
  store: { canonicalTimeline: (id: string) => Envelope[] | undefined; openSession: (id: string) => void },
  goLive: (socket: FakeSocket) => Promise<void>,
  fireScheduledRetry: (before: number) => Promise<FakeSocket>,
): Promise<void> {
  const sessionId = "split-reply";
  const update = (seq: number, fields: Record<string, unknown>) => ({ session_id: sessionId, seq, kind: "update", update: fields });
  const chunk = (seq: number, text: string) =>
    update(seq, { sessionUpdate: "agent_message_chunk", messageId: "m", content: { type: "text", text } });
  const child = update(11, { sessionUpdate: SUBAGENT_UPDATE, sessionId: "c", revision: 1, state: "running", observedSeq: 11 });
  const reads: { events: unknown[]; watermark: number }[] = [];
  let requests = 0;
  const originalFetch = globals.fetch;
  globals.fetch = (input: unknown): Promise<Response> => {
    if (!String(input).includes(`/api/sessions/${sessionId}/bootstrap`)) return Promise.resolve(new Response(null, { status: 404 }));
    requests += 1;
    const read = reads.length > 1 ? reads.shift()! : reads[0]!;
    return Promise.resolve(Response.json({
      messages: [{ type: "snapshot", session_id: sessionId, reached_start: true, events: read.events }],
      subagent_state: { session_id: sessionId, epoch: "e", watermark_seq: read.watermark, complete: true, incarnation: null, items: [] },
    }));
  };
  const reply = () => (store.canonicalTimeline(sessionId) ?? [])
    .map((event) => event.kind === "update" ? event.update.content?.text ?? "" : "").join("");
  try {
    let socket = FakeSocket.all.at(-1)!;
    await goLive(socket);
    reads.push({ events: [], watermark: 9 });
    store.openSession(sessionId);
    await until(() => requests >= 1);
    await settle(50);
    for (const envelope of [chunk(10, "界"), child, chunk(12, "面"), chunk(13, " done")]) {
      socket.receive({ type: "event", envelope });
    }
    await settle(50);
    assertEquals(reply(), "界面 done");

    // The rows hold chunk 14 already, but the watermark was read before it.
    reads.splice(0, 1, { events: [chunk(10, "界面 done!"), child], watermark: 13 });
    const before = FakeSocket.all.length;
    const seen = requests;
    socket.drop();
    socket = await fireScheduledRetry(before);
    await goLive(socket);
    await until(() => requests > seen);
    await settle(50);
    assertEquals(reply(), "界面 done!");
    socket.receive({ type: "event", envelope: chunk(14, "!") });
    socket.receive({ type: "event", envelope: chunk(15, "?") });
    await settle(50);
    // Nobody can place chunk 14 yet, so it is kept rather than lost.
    assertEquals(reply(), "界面 done!!?");
    const end = { session_id: sessionId, seq: 16, kind: "turn_end", stop_reason: "end_turn" };
    reads.splice(0, 1, { events: [chunk(10, "界面 done!?"), child, end], watermark: 16 });
    const doubted = requests;
    socket.receive({ type: "event", envelope: end });
    await until(() => requests === doubted + 1);
    await settle(100);
    assertEquals(reply(), "界面 done!?");
    socket.receive({ type: "event", envelope: { ...end, seq: 17 } });
    await settle(100);
    assertEquals(requests, doubted + 1);
  } finally {
    globals.fetch = originalFetch;
  }
}
