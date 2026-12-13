import { spyOn, test } from "bun:test";
import { assert, assertEquals } from "../../tools/test-assert";
import { deliveryDiagnostic, draftLocal, observeMutation, settlementReporter } from "./deliveryUiTelemetry";
import { UiTelemetryClient, type UiTelemetryBatchPayload } from "./uiTelemetry";

test("delivery diagnostics correlate breadcrumbs without content", async () => {
  const batches: UiTelemetryBatchPayload[] = [];
  const client = new UiTelemetryClient({
    scheduleIdle: () => () => {},
    send: (_, body) => {
      batches.push(JSON.parse(body));
    },
  });
  deliveryDiagnostic(
    "delivery",
    "sess-1",
    "send.attempt",
    { mode: "send", doc_len: 4 },
    "breadcrumb",
    client,
  );
  deliveryDiagnostic(
    "delivery",
    "sess-1",
    "anomaly.timeout",
    { cmid: "c1", raw_text: "private" },
    "anomaly",
    client,
  );
  await client.flush();
  const events = batches[0]!.events;
  assertEquals(
    events.map((e) => e.code),
    ["delivery.send.attempt", "delivery.anomaly.timeout"],
  );
  assert(events.every((e) => e.trace_id === "s:sess-1"));
  assertEquals(events[0]!.fields.incident, events[1]!.fields.incident);
  assert(!JSON.stringify(events).includes("private"));
});

test("draft revision correlates writes and settlement records contain only structural fields", async () => {
  const batches: UiTelemetryBatchPayload[] = [];
  const client = new UiTelemetryClient({
    scheduleIdle: () => () => {},
    send: (_, body) => {
      batches.push(JSON.parse(body));
    },
  });
  const draft = {
    text: "private document",
    attachments: [{ filename: "private filename", url: "private URL" }],
  };
  draftLocal("sess-2", "persist", draft, "ls", client);
  draftLocal("sess-2", "persist", draft, "idb", client);
  deliveryDiagnostic("draft", "sess-2", "anomaly.idb_write_failed", {}, "anomaly", client);
  const settle = settlementReporter(
    "sess-2",
    { ...draft, cmid: "c2", draftRevision: 9 },
    "send",
    client,
  );
  settle("prefix_stripped", 3, 0, draft.text.length);
  settle("skipped_stale", 3, 0);
  await client.flush();
  const events = batches.flatMap((batch) => batch.events);
  const writes = events.filter((event) => event.code === "draft.local.persist");
  assertEquals(writes.length, 2);
  assertEquals(writes[0]!.fields.revision, writes[1]!.fields.revision);
  assertEquals(writes[0]!.fields.doc_len, draft.text.length);
  assert(
    events.some(
      (event) => event.code === "delivery.anomaly.settle_skipped" && event.fields.cmid === "c2",
    ),
  );
  assert(!JSON.stringify(events).includes("private"));
});

test("queue evidence connects the capture to the distinct durable outbox operation", async () => {
  const record = spyOn(UiTelemetryClient.prototype, "record").mockImplementation(() => {});
  try {
    await observeMutation(
      "sess-1", "submitPrompt", "outbox-id", 0, async () => {}, "row",
      { target: "transcript", connected: true, attachment_count: 0 },
      "capture-id",
    );
    assertEquals(record.mock.calls.map(([, , code, , fields]) => [
      code, fields?.cmid, fields?.op_id,
    ]), [
      ["queue.mutation", "capture-id", "outbox-id"],
      ["delivery.outbox.persist", "outbox-id", undefined],
    ]);
  } finally {
    record.mockRestore();
  }
});
