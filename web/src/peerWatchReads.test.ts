import { sleep, test } from "../../next/gui/fixture/time.ts";
import { assertEquals } from "../../tools/test-assert.ts";
import { type PeerWatch, readPeerWatches } from "./api/peerWatchesApi";
import { peerWatchReads } from "./peerWatchReads";

const queued: PeerWatch = {
  sender: "planner",
  target: "executor",
  prompt: "brief",
  kind: "create",
  started_at_ms: 1,
  state: "queued",
  attention: null,
  last_reminder: null,
  preset: null,
};

test("watch bursts share one in-flight read and a trailing snapshot", async () => {
  const pending: { signal: AbortSignal; finish: (rows: PeerWatch[]) => void }[] = [];
  const published: (readonly PeerWatch[])[] = [];
  const reads = peerWatchReads(
    (signal) => new Promise((finish) => pending.push({ signal, finish })),
    (rows) => published.push(rows),
  );
  reads.invalidate();
  for (let i = 0; i < 20; i += 1) reads.invalidate();
  assertEquals(pending.length, 1);
  assertEquals(pending[0]?.signal.aborted, false);
  pending[0]?.finish([queued]);
  await Promise.resolve();
  assertEquals(published, [[queued]]);
  assertEquals(pending.length, 2);
  reads.dispose();
  assertEquals(pending[1]?.signal.aborted, true);
  pending[1]?.finish([]);
  await Promise.resolve();
  assertEquals(published, [[queued]]);
});

test("a failed watch refresh clears the stale snapshot and retries", async () => {
  const originalFetch = globalThis.fetch;
  const responses = [
    Response.json({ watches: [queued] }),
    new Response(null, { status: 502 }),
    Response.json({ watches: [] }),
    new Response(null, { status: 403 }),
  ];
  globalThis.fetch = (async (input, init) => {
    if (input !== "/api/sessions/planner/watches") return originalFetch(input, init);
    const response = responses.shift();
    if (!response) throw new Error("unexpected watch request");
    return response;
  }) as typeof fetch;
  const published: (readonly PeerWatch[])[] = [];
  const reads = peerWatchReads(
    (signal) => readPeerWatches("planner", signal),
    (rows) => published.push(rows),
  );
  try {
    reads.invalidate();
    await sleep(0);
    assertEquals(published, [[queued]]);
    reads.invalidate();
    await sleep(0);
    assertEquals(published, [[queued], []]);
    const deadline = Date.now() + 2500;
    while (published.length < 3 && Date.now() < deadline) await sleep(20);
    assertEquals(published, [[queued], [], []]);
    assertEquals(await readPeerWatches("planner", new AbortController().signal), []);
  } finally {
    reads.dispose();
    globalThis.fetch = originalFetch;
  }
});
