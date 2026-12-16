import { SignalCodes, UI_DOMAIN_EVENTS, type UiSignalCode } from "./signalCodes.generated";
import { test } from "bun:test";
import type { SpoolState, BoundSpool } from "./uiSignalSpool";
import { assert, assertEquals } from "../../tools/test-assert.ts";
import {
  UI_TELEMETRY_DOMAINS,
  sanitizeUiTraceId,
  UiTelemetryClient,
  type UiTelemetryBatchPayload,
} from "./uiTelemetry.ts";

test("UiTelemetryClient defers idle flush while scroll or IME is busy", async () => {
  const sent: UiTelemetryBatchPayload[] = [];
  let scheduled: (() => void) | null = null;
  const client = new UiTelemetryClient({
    batchThreshold: 2,
    scheduleIdle: (cb) => {
      scheduled = cb;
      return () => {
        scheduled = null;
      };
    },
    send: (_url, body) => {
      sent.push(JSON.parse(body) as UiTelemetryBatchPayload);
    },
    identity: () => ({ platform: "ios", surface: "mobile", build: "test.js" }),
  });

  client.setBusy("scroll", true);
  client.record(
    "transcript",
    "info",
    "transcript.scroll.follow",
    "Detached",
    {
      trigger: "touch",
      from_bottom: 120,
    },
    "s:abc",
  );
  client.record(
    "transcript",
    "info",
    "transcript.scroll.gesture",
    "Settled",
    {
      duration_ms: 340,
    },
    "s:abc",
  );
  assertEquals(scheduled, null);
  assertEquals(sent.length, 0);

  client.setBusy("scroll", false);
  assert(scheduled !== null);
  scheduled!();
  await client.flush();
  assertEquals(sent.length, 1);
  assertEquals(sent[0]!.events.length, 2);
  assertEquals(sent[0]!.platform, "ios");
  assertEquals(sent[0]!.surface, "mobile");
});

test("[ci-count] UiTelemetryClient keeps post-IME typing cooldown before flushing", async () => {
  let clock = 10_000;
  let scheduled = 0;
  const client = new UiTelemetryClient({
    now: () => clock,
    batchThreshold: 2,
    scheduleIdle: () => {
      scheduled++;
      return () => {};
    },
    send: () => 204,
    identity: () => ({ platform: "macos", surface: "desktop", build: "test.js" }),
  });
  client.setBusy("ime", true);
  client.record("richtext", "info", "richtext.ime.session", "IME", { duration_ms: 400 });
  client.record("richtext", "info", "richtext.mdlive.composing_resume", "Resume", {});
  // Mirrors compositionend capture listener: noteTyping() runs before setBusy("ime", false)
  // so consecutive CJK words do not trigger an immediate IDB/serialization flush.
  client.noteTyping();
  client.setBusy("ime", false);
  assertEquals(client.interactionBusy, true);
  assertEquals(scheduled, 0);
  clock += 1_500;
  assertEquals(client.interactionBusy, false);
});

test("UiTelemetryClient attaches breadcrumbs to anomalies and drops sensitive keys", async () => {
  const sent: UiTelemetryBatchPayload[] = [];
  const client = new UiTelemetryClient({
    scheduleIdle: (cb) => {
      cb();
      return () => {};
    },
    send: (_url, body) => {
      sent.push(JSON.parse(body) as UiTelemetryBatchPayload);
    },
    identity: () => ({ platform: "macos", surface: "desktop", build: "dev" }),
  });

  client.breadcrumb(
    "richtext",
    "richtext.mdlive.rebuild",
    "Fast rebuild",
    {
      duration_ms: 1.234,
      doc_lines: 4,
      prompt: "must-strip",
      document_text: "must-strip",
    },
    "ed:1",
  );
  client.anomaly(
    "richtext",
    "richtext.anomaly.caret_zero_after_swap",
    "Caret reset",
    {
      doc_len: 42,
      caret_after: 0,
      clipboard_raw: "must-strip",
    },
    "ed:1",
  );

  await client.flush();
  assertEquals(sent.length, 1);
  const events = sent[0]!.events;
  assertEquals(events.length, 2);
  assertEquals(events[0]!.code, "richtext.mdlive.rebuild");
  assertEquals(events[0]!.fields.breadcrumb, true);
  // Context-only copies are not independent failure observations, even when
  // the copied code's field schema has no legacy breadcrumb field.
  assertEquals("context_only" in events[0]!, true);
  assertEquals(events[0]!.fields.duration_ms, 1.2);
  assertEquals(events[0]!.fields.prompt, undefined);
  assertEquals(events[0]!.fields.document_text, undefined);
  assertEquals(events[1]!.code, "richtext.anomaly.caret_zero_after_swap");
  assertEquals(events[1]!.level, "warning");
  assertEquals(events[1]!.fields.incident, events[0]!.fields.incident);
  assertEquals(events[1]!.fields.clipboard_raw, undefined);
});

test("UiTelemetryClient bounds queue size, prioritizes warnings, and retains transient failed sends", async () => {
  let sendCount = 0;
  const client = new UiTelemetryClient({
    maxQueue: 4,
    batchThreshold: 99,
    rateBudgetPerDomain: 100,
    send: () => {
      sendCount += 1;
      return Promise.reject(new Error("offline"));
    },
    identity: () => ({ platform: "web", surface: "desktop", build: "dev" }),
  });

  client.record("transcript", "warn", "transcript.scroll.anomaly.unexpected_jump", "Keep me");
  for (let i = 0; i < 6; i += 1) {
    client.record("transcript", "debug", "transcript.scroll.gesture_start", `Step ${i}`);
  }
  assertEquals(client.pendingCount, 4);
  assert(client.droppedCount >= 3);

  await client.flush(false);
  assertEquals(sendCount, 1);
  assert(client.pendingCount >= 4);
});

test("sanitizeUiTraceId strips unsafe characters and prefixes cleanly", () => {
  assertEquals(sanitizeUiTraceId("s", "sess-1234_abc"), "s:sess-1234_abc");
  assertEquals(sanitizeUiTraceId("ed", "bad/id with spaces!"), "ed:badidwithspaces");
  assertEquals(sanitizeUiTraceId("s", ""), undefined);
});

for (const target of ["draft", "queue", "delivery", "network"] as const) {
  test(`incident isolation and accounting in ${target}`, async () => {
    const sent: UiTelemetryBatchPayload[] = [];
    const client = new UiTelemetryClient({
      rateBudgetPerDomain: 1,
      scheduleIdle: () => () => {},
      send: (_url, body) => {
        sent.push(JSON.parse(body));
      },
    });
    for (const domain of UI_TELEMETRY_DOMAINS) {
      const code = Object.values(UI_DOMAIN_EVENTS[domain])[0]! as UiSignalCode;
      client.breadcrumb(domain, code, "step");
      client.record(domain, "info", code, "ok");
      client.record(domain, "info", code, "extra");
    }
    assertEquals(client.droppedCount, UI_TELEMETRY_DOMAINS.length);
    const anomaly = Object.values(UI_DOMAIN_EVENTS[target]).find((code) =>
      code.includes(".anomaly."),
    )!;
    client.anomaly(target, anomaly, "failure");
    await client.flush();
    const incident = sent.flatMap((batch) => batch.events).filter((event) => event.fields.incident);
    assertEquals(incident.length, 4);
    assert(incident.every((event) => event.code.startsWith(`${target}.`)));
    client.clear();
    client.anomaly(target, anomaly, "failure");
    await client.flush();
    assert(sent.at(-1)!.events.some((event) => event.code === anomaly));
  });
}

function fakeSpool(): { bound: BoundSpool; state: () => SpoolState | null } {
  let stored: SpoolState | null = null;
  return {
    bound: {
      key: "dataset-fixture",
      cache: {
        load: async () => (stored === null ? null : structuredClone(stored)),
        update: async (merge) => {
          stored = merge(stored === null ? null : structuredClone(stored));
        },
        discard: async () => {
          stored = null;
        },
      },
    },
    state: () => stored,
  };
}

test("offline_signals_are_spooled_and_flushed_after_reconnect", async () => {
  const disk = fakeSpool();
  let online = false,
    now = 10_000,
    status = 503;
  const sent: string[] = [];
  const options = {
    now: () => now,
    online: () => online,
    principal: () => "owner-a",
    openSpool: async () => disk.bound,
    withLease: async (_key: string, drain: () => Promise<void>) => {
      await drain();
    },
    send: async (_url: string, body: string) => {
      sent.push(body);
      return status;
    },
    identity: () => ({ platform: "web" as const, surface: "desktop" as const, build: "build-a" }),
  };
  const first = new UiTelemetryClient(options);
  first.record("network", "warn", "network.anomaly.ws_error", "browser failure", { attempt: 1 });
  await first.flush();
  assertEquals(sent.length, 0);
  assertEquals(disk.state()?.items.length, 1);
  // Reload a client while the same dataset is offline; the disk owns the record.
  const next = new UiTelemetryClient(options);
  online = true;
  await next.flush();
  assertEquals(sent.length, 1);
  const batch = JSON.parse(sent[0]!) as UiTelemetryBatchPayload;
  assertEquals(batch.events[0]?.code, "network.anomaly.ws_error");
  assertEquals(batch.principal, "owner-a");
  status = 204;
  now += 10_000;
  await next.flush();
  assertEquals(sent[1], sent[0]); // body AND batch_id immutable across retry
  assertEquals(disk.state()?.batch, null);
});

test("sign_out_clears_spool_and_principal_change_never_uploads_previous_records", async () => {
  const disk = fakeSpool();
  let principal = "owner-a",
    online = false;
  const sent: string[] = [];
  const client = new UiTelemetryClient({
    principal: () => principal,
    online: () => online,
    openSpool: async () => disk.bound,
    send: (_url, body) => {
      sent.push(body);
      return 204;
    },
  });
  client.record("network", "warn", "network.anomaly.ws_error", "failed");
  await client.flush();
  assertEquals(disk.state()?.items.length, 1);
  principal = "owner-b";
  online = true;
  await client.flush();
  assertEquals(sent.length, 0);
  await client.sealAndClear();
  assertEquals(disk.state(), null);
});

test("overflow_evicts_low_levels_first_and_reports_client_dropped", async () => {
  const disk = fakeSpool();
  const sent: UiTelemetryBatchPayload[] = [];
  const client = new UiTelemetryClient({
    maxQueue: 3,
    rateBudgetPerDomain: 100,
    openSpool: async () => disk.bound,
    send: (_url, body) => {
      sent.push(JSON.parse(body));
      return 204;
    },
  });
  client.record("network", "warn", "network.anomaly.ws_error", "important");
  client.record("network", "warn", "network.anomaly.ws_connect_timeout", "important");
  client.record("network", "info", "network.ws.lifecycle", "low");
  client.record("network", "warn", "network.anomaly.ws_bootstrap_timeout", "important");
  client.record("network", "debug", "network.ws.lifecycle", "new low");
  await client.flush();
  const rows = sent.flatMap((batch) => batch.events);
  assertEquals(rows.filter((row) => row.code.startsWith("network.anomaly")).length, 3);
  assertEquals(rows.filter((row) => row.code === "network.ws.lifecycle").length, 0);
  assertEquals(rows.find((row) => row.code === "signals.client_dropped")?.fields, {
    count: 2,
    cause: "overflow",
    channel: "ui",
  });
});

test("authentication pause preserves the exact batch until the same principal resumes", async () => {
  const disk = fakeSpool();
  const bodies: string[] = [];
  let status = 403;
  const client = new UiTelemetryClient({
    principal: () => "owner-a",
    openSpool: async () => disk.bound,
    send: (_url, body) => {
      bodies.push(body);
      return status;
    },
  });
  client.record("network", "warn", "network.anomaly.ws_error", "failure");
  await client.flush();
  assertEquals(bodies.length, 1);
  status = 204;
  await client.flush();
  assertEquals(bodies.length, 1);
  // A frozen page principal is not fresh authentication evidence.
  // A different account (or an unqualified cookie-change event) cannot
  // release the paused batch.
  client.resumeAuthenticated("owner-b");
  await client.flush();
  assertEquals(bodies.length, 1);
  client.resumeAuthenticated();
  await client.flush();
  assertEquals(bodies.length, 1);
  client.resumeAuthenticated("owner-a");
  await client.flush();
  assertEquals(bodies[1], bodies[0]);
  assertEquals(disk.state()?.batch, null);
});

test("dataset_invalidation_fences_persisted_and_memory_signal_uploads", async () => {
  const disk = fakeSpool();
  const authority = new AbortController();
  let online = false;
  const sent: string[] = [];
  const options = {
    principal: () => "owner-a",
    dataset: async () => ({ id: "dataset-fixture", signal: authority.signal }),
    online: () => online,
    openSpool: async () => disk.bound,
    send: (_url: string, body: string) => {
      sent.push(body);
      return 204;
    },
  };
  const client = new UiTelemetryClient(options);
  client.record("network", "warn", "network.anomaly.ws_error", "failure");
  await client.flush();
  authority.abort();
  online = true;
  await client.flush();
  assertEquals(sent.length, 0);
});

test("cross_tab_signout_fences_stale_writer_instead_of_recreating_spool", async () => {
  const disk = fakeSpool();
  let epoch = "one",
    online = false;
  const sent: string[] = [];
  const fence = () => ({
    epoch: "one",
    allowLegacy: true,
    current: () => epoch === "one",
    advance: () => {
      epoch = "two";
      return undefined;
    },
    end: () => {},
  });
  const options = {
    principal: () => "owner-a",
    online: () => online,
    openSpool: async () => disk.bound,
    send: (_url: string, body: string) => {
      sent.push(body);
      return 204;
    },
  };
  const first = new UiTelemetryClient({ ...options, fence: fence() });
  const stale = new UiTelemetryClient({ ...options, fence: fence() });
  first.record("network", "warn", "network.anomaly.ws_error", "one");
  await first.flush();
  stale.record("network", "warn", "network.anomaly.ws_error", "stale");
  await first.sealAndClear();
  online = true;
  await stale.flush();
  assertEquals(sent.length, 0);
  assertEquals(disk.state(), null);
});

test("delayed_old_tab_cleanup_preserves_new_shared_epoch", async () => {
  const disk = fakeSpool();
  let activeEpoch = "0:old";
  const create = (epoch: string) =>
    new UiTelemetryClient({
      principal: () => "owner-a",
      online: () => false,
      openSpool: async () => disk.bound,
      fence: {
        epoch,
        allowLegacy: epoch === "0:old",
        current: () => activeEpoch === epoch,
        advance: () => undefined,
        end: () => {},
      },
    });
  const old = create(activeEpoch);
  old.record("network", "warn", "network.anomaly.ws_error", "old");
  await old.flush();
  activeEpoch = "1:new";
  const next = create(activeEpoch);
  next.record("network", "warn", "network.anomaly.ws_connect_timeout", "new");
  await next.flush();
  await old.sealFromPeer();
  assertEquals(disk.state()?.epoch, "1:new");
  assertEquals(
    disk.state()?.items.map((item) => item.event.code),
    ["network.anomaly.ws_connect_timeout"],
  );
});

test("signal_upload_transport_receives_the_bound_dataset_identity", async () => {
  const seen: (string | undefined)[] = [];
  const authority = new AbortController();
  const client = new UiTelemetryClient({
    dataset: async () => ({ id: "dataset-fixture", signal: authority.signal }),
    send: (_url, _body, _keepalive, _signal, datasetId) => {
      seen.push(datasetId);
      return 204;
    },
  });
  client.record("network", "warn", "network.anomaly.ws_error", "fixture");
  await client.flush();
  assertEquals(seen, ["dataset-fixture"]);
});
test("permanent rejection drops poison batch and reports the bounded cause", async () => {
  const disk = fakeSpool();
  const bodies: UiTelemetryBatchPayload[] = [];
  let status = 400;
  const client = new UiTelemetryClient({
    openSpool: async () => disk.bound,
    send: (_url, body) => {
      bodies.push(JSON.parse(body));
      return status;
    },
  });
  client.record("network", "warn", "network.anomaly.ws_error", "failure");
  await client.flush();
  assertEquals(disk.state()?.batch, null);
  status = 204;
  await client.flush();
  assertEquals(bodies[1]?.events[0]?.code, "signals.client_dropped");
  assertEquals(bodies[1]?.events[0]?.fields, { count: 1, cause: "rejected", channel: "ui" });
});

test("ordinary traffic cannot consume the reserved failure ring", async () => {
  const sent: UiTelemetryBatchPayload[] = [];
  const client = new UiTelemetryClient({
    rateBudgetPerDomain: 1,
    scheduleIdle: () => () => {},
    send: (_url, body) => {
      sent.push(JSON.parse(body));
    },
  });
  client.record("network", "info", SignalCodes.NetworkHttpCompleted, "traffic");
  client.record("network", "info", SignalCodes.NetworkHttpCompleted, "more traffic");
  client.record("network", "warn", SignalCodes.NetworkHttpFailed, "failure");
  await client.flush();
  assert(
    sent
      .flatMap((batch) => batch.events)
      .some((event) => event.code === SignalCodes.NetworkHttpFailed),
  );
});

test("low_priority_retry_is_evicted_whole_before_new_failures", async () => {
  const disk = fakeSpool();
  const bodies: UiTelemetryBatchPayload[] = [];
  let now = 10_000;
  let status = 503;
  const client = new UiTelemetryClient({
    now: () => now,
    rateBudgetPerDomain: 100,
    spoolLimits: { count: 3 },
    openSpool: async () => disk.bound,
    send: (_url, body) => {
      bodies.push(JSON.parse(body));
      return status;
    },
  });
  for (let i = 0; i < 3; i++)
    client.record("network", "info", SignalCodes.NetworkHttpCompleted, "traffic");
  await client.flush();
  const retry = disk.state()!.batch!;
  assertEquals(retry.count, 3);
  now += 100;
  client.record("network", "warn", SignalCodes.NetworkHttpFailed, "new failure");
  client.record("network", "warn", SignalCodes.NetworkAnomalyWsError, "new failure");
  status = 204;
  await client.flush();
  assertEquals(disk.state()?.batch, null);
  assertEquals(bodies.length, 2);
  assert(bodies[1]!.batch_id !== retry.id);
  assertEquals(bodies[1]!.events.filter((event) => event.level === "warning").length, 3);
  assertEquals(
    bodies[1]!.events.find((event) => event.code === SignalCodes.SignalsClientDropped)?.fields
      .count,
    3,
  );
});

test("pagehide_retracts_provisional_memory_loss_after_successful_persistence", async () => {
  const disk = fakeSpool();
  const original = Object.getOwnPropertyDescriptor(globalThis, "sessionStorage");
  const markers = new Map<string, string>();
  Object.defineProperty(globalThis, "sessionStorage", {
    configurable: true,
    value: {
      setItem: (key: string, value: string) => markers.set(key, value),
      getItem: (key: string) => markers.get(key) ?? null,
      removeItem: (key: string) => markers.delete(key),
    },
  });
  try {
    const client = new UiTelemetryClient({
      principal: () => "pagehide-owner",
      online: () => false,
      openSpool: async () => disk.bound,
    });
    client.record("network", "warn", SignalCodes.NetworkHttpFailed, "failure");
    client.accountPagehide();
    assertEquals(markers.has("matrix:signal-loss:pagehide-owner"), true);
    await client.flush(true);
    client.accountPagehide();
    assertEquals(markers.has("matrix:signal-loss:pagehide-owner"), false);
    assertEquals(
      disk.state()?.items.map((item) => item.event.code),
      [SignalCodes.NetworkHttpFailed],
    );
  } finally {
    if (original) Object.defineProperty(globalThis, "sessionStorage", original);
    else Reflect.deleteProperty(globalThis, "sessionStorage");
  }
});
