import { test } from "bun:test";
import { assert, assertEquals } from "../../tools/test-assert.ts";
import { SignalCodes } from "./signalCodes.generated";
import {
  appendSpool,
  DEFAULT_SPOOL_LIMITS,
  emptySpool,
  prepareSpoolBatch,
  spoolItem,
  type SignalIdentity,
  type SpoolLimits,
} from "./uiSignalSpool";

const IDENTITY: SignalIdentity = {
  build: "test-build",
  platform: "macos",
  surface: "desktop",
};

const LIMITS: SpoolLimits = {
  ...DEFAULT_SPOOL_LIMITS,
  maxBatch: 48,
  maxBodyBytes: 64 * 1024,
};

test("[PERF-CI] prepareSpoolBatch packs 48 events in linear JSON.stringify passes with exact UTF-8 byte counts", () => {
  const state = emptySpool();
  const baseTs = 1_797_139_000_000;
  const items = Array.from({ length: 48 }, (_, i) =>
    spoolItem(
      {
        ts_ms: baseTs + i * 10,
        level: "info",
        code: SignalCodes.RichtextImeSession,
        msg: `中文输入法测试 😀 "quote" \\ line ${i}`,
        fields: { index: i, label: `片段-${i}-🚀` },
      },
      IDENTITY,
    ),
  );
  appendSpool(state, items, LIMITS, baseTs + 500);

  let stringifyCalls = 0;
  const origStringify = JSON.stringify;
  JSON.stringify = ((...args: Parameters<typeof JSON.stringify>) => {
    stringifyCalls += 1;
    return origStringify(...args);
  }) as typeof JSON.stringify;

  let batch: ReturnType<typeof prepareSpoolBatch>;
  try {
    batch = prepareSpoolBatch(state, LIMITS, baseTs + 1000, IDENTITY, "principal-1");
  } finally {
    JSON.stringify = origStringify;
  }

  assert(batch !== null, "expected a prepared batch");
  assertEquals(batch.count, 48);
  // Linear: 1 empty envelope + 48 single-event serializations (never quadratic 1..48).
  assert(
    stringifyCalls <= 49,
    `expected <=49 JSON.stringify calls for 48 events, got ${stringifyCalls}`,
  );
  const actualBytes = new TextEncoder().encode(batch.body).byteLength;
  assertEquals(batch.bytes, actualBytes);
  const parsed = JSON.parse(batch.body) as {
    build: string;
    platform: string;
    surface: string;
    principal: string;
    batch_id: string;
    events: Array<{ msg: string; fields?: { index?: number } }>;
  };
  assertEquals(parsed.build, IDENTITY.build);
  assertEquals(parsed.principal, "principal-1");
  assertEquals(parsed.batch_id, batch.id);
  assertEquals(parsed.events.length, 48);
  assertEquals(parsed.events[0]?.fields?.index, 0);
  assertEquals(parsed.events[47]?.fields?.index, 47);
  assertEquals(batch.reportsOnly, false);
  // Retry returns the exact same immutable batch body without re-serializing.
  assertEquals(
    prepareSpoolBatch(state, LIMITS, baseTs + 2000, IDENTITY, "principal-1")?.body,
    batch.body,
  );
});

test("prepareSpoolBatch enforces maxBodyBytes and drops oversized first events identically", () => {
  const state = emptySpool();
  const baseTs = 1_797_139_100_000;
  appendSpool(
    state,
    [
      spoolItem(
        {
          ts_ms: baseTs,
          level: "info",
          code: SignalCodes.RichtextImeSession,
          msg: "x".repeat(500),
        },
        IDENTITY,
      ),
      spoolItem(
        {
          ts_ms: baseTs + 1,
          level: "info",
          code: SignalCodes.RichtextImeSession,
          msg: "ok",
        },
        IDENTITY,
      ),
    ],
    LIMITS,
    baseTs + 1,
  );
  const tightLimits: SpoolLimits = { ...LIMITS, maxBodyBytes: 320 };
  const batch = prepareSpoolBatch(state, tightLimits, baseTs + 2, IDENTITY, "principal-1");
  assert(batch !== null);
  assertEquals(batch.count, 1);
  assertEquals(state.drops.oversized, 1);
  assert(batch.bytes <= tightLimits.maxBodyBytes);
  assertEquals(batch.bytes, new TextEncoder().encode(batch.body).byteLength);
});
