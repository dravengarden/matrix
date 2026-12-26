import { present } from "./fixtures.ts";
import { test } from "bun:test";
import { assert, assertEquals, assertThrows } from "../../tools/test-assert.ts";
import {
  ActorSdkValidationError,
  ActorTestHarness,
  canAutoRetryEffect,
  classifyPackDeploy,
  computeBudgetSettlement,
  isEffectAmbiguous,
  isEffectTerminal,
  isRollbackExempt,
  transition,
  type EffectClass,
  type EffectRecord,
  type PackManifest,
} from "./index.ts";

const digest = "a1".repeat(32);
const binding = {
  bindingKey: "session",
  kind: "tab",
  resourceId: "tab1",
  metadata: null,
  expiresAtMs: 100,
};
const harness = () => new ActorTestHarness({ actorId: "a", initialState: 0, dailyCapMinor: 10 });
const propose = (version = 0, id = "op") => transition<number>("a", version, id);
function hold(
  version: number,
  effectId: string,
  reservedMinor: number,
  kind: EffectClass = "idempotent",
) {
  return propose(version, effectId)
    .reserveEffect({ effectId, class: kind, payload: null })
    .reserveBudget({ effectId, reservedMinor });
}
function invalid(fn: () => unknown, field: string, value: unknown) {
  const error = assertThrows(fn, ActorSdkValidationError, field);
  assertEquals(error.field, field);
  assertEquals(error.value, value);
  assert(error.constraint.length > 0 && error.message.includes(error.constraint));
  assert(error.message.includes(String(value)));
}

test("K1 detaches proposals and records a single log entry per revision", () => {
  const h = harness();
  const payload = { text: "before" };
  const builder = hold(0, "send", 3)
    .setState(1)
    .appendLog(payload)
    .emitMessage({ recipient: "b", payload })
    .scheduleWake({ atMs: 5, payload })
    .bindResource(binding)
    .referenceObject({ sha256: digest, sizeBytes: 12, contentType: "text/plain" });
  const t = builder.build();
  builder.appendLog("later");
  payload.text = "after";
  assertEquals(present(t.objects[0]).sha256, digest);
  assertEquals(h.commit(t), { version: 1, opId: "send", replay: false });
  assertEquals(h.snapshot, { actorId: "a", version: 1, state: 1 });
  assertEquals(h.log, [{ version: 1, opId: "send", atMs: 0, events: [{ text: "before" }] }]);
  assertEquals(h.budget.reservedMinor, 3);
  assertEquals(present(h.listUnreleasedResources()[0]).ownerActorId, "a");
  assertEquals(h.deliverPendingMessages(), [{ recipient: "b", payload: { text: "before" } }]);
  assertEquals(h.deliverPendingMessages(), []);
});

test("validation points to the offending input and its constraint", () => {
  for (const sha256 of ["", digest.toUpperCase(), digest.slice(1), digest + "0", "g".repeat(64)])
    invalid(
      () => propose().referenceObject({ sha256, sizeBytes: 1 }).build(),
      "objects[0].sha256",
      sha256,
    );
  invalid(
    () => propose().referenceObject({ sha256: digest, sizeBytes: -1 }).build(),
    "objects[0].sizeBytes",
    -1,
  );
  invalid(() => propose(-1).build(), "expectedVersion", -1);
  invalid(() => propose(0, "").build(), "opId", "");
  invalid(
    () => propose().bindResource(binding).releaseResource("tab2", "session", 1).build(),
    "resources[1].bindingKey",
    "session",
  );
  invalid(
    () => propose().reserveBudget({ effectId: "x", reservedMinor: 1 }).build(),
    "reservations[0].effectId",
    "x",
  );
  invalid(
    () => propose().bindResource(binding).releaseResource("tab1", "other", 1).build(),
    "resources[1].resourceId",
    "tab1",
  );
  for (const n of [-1, 0.1, Number.MAX_SAFE_INTEGER + 1, Infinity, NaN]) {
    invalid(() => hold(0, "x", n).build(), "reservations[0].reservedMinor", n);
    invalid(() => computeBudgetSettlement(n, 1), "reservedMinor", n);
    invalid(() => computeBudgetSettlement(1, n), "actualMinor", n);
  }
});

test("optional undefined fields replay as omitted while JSON payloads stay strict", () => {
  const h = harness();
  const object = { sha256: digest, sizeBytes: 12 };
  const t = propose()
    .referenceObject({ ...object, contentType: undefined })
    .build();
  h.commit({ ...t, state: undefined });
  assert(h.commit(propose().referenceObject(object).build()).replay);
  assertEquals(h.snapshot.state, 0);
  invalid(() => propose().appendLog(NaN).build(), "events[0]", NaN);
  invalid(() => propose().setState(Infinity).build(), "state", Infinity);
  invalid(
    () => transition<{ nested: undefined }>("a", 0, "x").setState({ nested: undefined }).build(),
    "state.nested",
    undefined,
  );
  invalid(
    () => {
      const invalidEvent = propose().appendLog(null).build();
      Object.defineProperty(invalidEvent.events, 0, { value: undefined });
      h.commit(invalidEvent);
    },
    "events[0]",
    undefined,
  );
});

test("K2 retry admission distinguishes reconciliation from a lost unsent attempt", () => {
  const h = harness();
  h.commit(hold(0, "send", 10).build());
  const base = present(h.effects[0]);
  const reconciled = {
    idempotent: "unknown",
    authoritative: "not_applied",
    unverifiable: null,
  } as const;
  for (const kind of ["idempotent", "authoritative", "unverifiable"] as const) {
    for (const execution of [
      "prepared",
      "running",
      "worker_lost",
      "stopped",
      "abandoned",
    ] as const) {
      for (const outcome of [
        "not_sent",
        "applied",
        "not_applied",
        "partially_applied",
        "unknown",
      ] as const) {
        for (const sentGeneration of [1, 2]) {
          const mayHaveSent = outcome !== "not_sent";
          const effect: EffectRecord = {
            ...base,
            class: kind,
            execution,
            outcome,
            mayHaveSent,
            attemptGeneration: 2,
            sentGeneration,
          };
          const prepared =
            execution === "prepared" && (!mayHaveSent || outcome === reconciled[kind]);
          const lostBeforeDispatch = execution === "worker_lost" && sentGeneration === 1;
          assertEquals(isEffectAmbiguous(effect), outcome === "unknown");
          assertEquals(isEffectTerminal(effect), false);
          assertEquals(canAutoRetryEffect(effect), prepared || lostBeforeDispatch);
          assertEquals(
            canAutoRetryEffect({ ...effect, settlement: computeBudgetSettlement(10, 0) }),
            false,
          );
        }
      }
    }
  }
  assert(canAutoRetryEffect({ ...base, execution: "worker_lost", attemptGeneration: 1 }));
  assert(!canAutoRetryEffect({ ...base, mayHaveSent: true }));
  assert(!canAutoRetryEffect({ ...base, outcome: "unknown" }));
});

test("reconciliation keeps the send flag and fences delayed attempts and receipts", () => {
  for (const kind of ["idempotent", "authoritative"] as const) {
    const h = harness();
    h.commit(hold(0, "send", 10, kind).build());
    const first = h.dispatchEffect("send", 0);
    h.workerLost("send", first);
    assert(!canAutoRetryEffect(present(h.effects[0])));
    invalid(() => h.dispatchEffect("send", first), "execution", "worker_lost");
    h.reconcileRetry("send", first, kind === "authoritative" ? "not_applied" : "idempotent");
    assert(canAutoRetryEffect(present(h.effects[0])));
    assert(present(h.effects[0]).mayHaveSent);
    assertEquals(h.budget.reservedMinor, 10);
    const second = h.dispatchEffect("send", first);
    invalid(() => h.settleEffect("send", first, "applied", 5), "attemptGeneration", first);
    h.settleEffect("send", second, "partially_applied", 0);
    assert(isEffectTerminal(present(h.effects[0])));
    assert(present(h.effects[0]).mayHaveSent);
    invalid(() => h.settleEffect("send", second, "applied", 5), "effectId", "send");
    assertEquals(h.budget.settledMinor, 0);
  }
});

test("Class 3 abandonment holds funds across midnight until evidence arrives", () => {
  const h = harness();
  h.commit(hold(0, "send", 10, "unverifiable").build());
  h.dispatchEffect("send", 0);
  h.workerLost("send", 1);
  const effect = present(h.effects[0]);
  assertEquals(effect.execution, "abandoned");
  assert(isEffectAmbiguous(effect) && !isEffectTerminal(effect) && !canAutoRetryEffect(effect));
  invalid(() => h.reconcileRetry("send", 1, "idempotent"), "proof", "idempotent");
  invalid(() => h.settleEffect("send", 1, "applied", 4), "evidenceRef", "");
  h.advanceClockAndFireWakes(86_400_000);
  invalid(() => h.commit(hold(1, "next", 1).build()), "reservedMinor", 1);
  h.settleEffect("send", 1, "applied", 4, "receipt");
  assertEquals(h.budget, { reservedMinor: 0, settledMinor: 0, dailyCapMinor: 10 });
  h.commit(hold(1, "next", 10).build());
});

test("settlement releases the full reservation and records actual overruns", () => {
  for (const [actualMinor, refundMinor, overrunMinor] of [
    [2, 8, 0],
    [10, 0, 0],
    [14, 0, 4],
  ] as const) {
    const h = harness();
    h.commit(hold(0, "send", 10).build());
    h.dispatchEffect("send", 0);
    assertEquals(h.settleEffect("send", 1, "applied", actualMinor), {
      reservedMinor: 10,
      actualMinor,
      refundMinor,
      overrunMinor,
    });
    assertEquals(h.budget, { dailyCapMinor: 10, reservedMinor: 0, settledMinor: actualMinor });
    if (refundMinor > 0) h.commit(hold(1, "next", refundMinor).build());
    else invalid(() => h.commit(hold(1, "next", 1).build()), "reservedMinor", 1);
  }
});

test("only known unprivileged first-party TypeScript artifacts classify as normal", () => {
  const pack: PackManifest = {
    origin: "first_party",
    kind: "actor_pack",
    artifactDigest: digest,
    heldCapabilities: ["read"],
  };
  assertEquals(classifyPackDeploy(pack), "normal");
  assertEquals(classifyPackDeploy({ ...pack, heldCapabilities: [] }), "normal");
  for (const change of [
    { origin: "third_party" },
    { kind: "other" },
    { kind: "new" },
    { origin: "new" },
    { artifactDigest: "" },
    { heldCapabilities: null },
    { heldCapabilities: new Array(2) },
    ...["secret", "custody", "deploy", "netmap", "host-admin", "unknown"].map((c) => ({
      heldCapabilities: ["read", c],
    })),
  ]) {
    const malformed = { ...pack };
    Object.assign(malformed, change);
    assertEquals(classifyPackDeploy(malformed), "cardea_approved");
  }
  assert(isRollbackExempt(digest, digest, true));
  assert(!isRollbackExempt(digest, digest, false));
  assert(!isRollbackExempt("b".repeat(64), digest, true));
  assert(!isRollbackExempt("", "", true));
});

test("op replay ignores object order, rejects conflicts and never requeues delivered work", () => {
  const h = harness();
  const t = hold(0, "send", 6)
    .emitMessage({ recipient: "b", payload: { a: 1, b: 2 } })
    .build();
  h.commit(t);
  h.deliverPendingMessages();
  h.commit(propose(1, "second").build());
  assertEquals(h.commit({ ...t, messages: [{ recipient: "b", payload: { b: 2, a: 1 } }] }), {
    opId: "send",
    version: 1,
    replay: true,
  });
  invalid(() => h.commit({ ...t, state: 2 }), "opId", "send");
  invalid(() => h.commit(propose().build()), "expectedVersion", 0);
  assertEquals(
    [h.log.length, h.snapshot.version, h.outbox.length, h.effects.length, h.budget.reservedMinor],
    [2, 2, 0, 1, 6],
  );
});

test("failed multi-effect admission leaves no mutation or seen operation", () => {
  const h = harness();
  const t = hold(0, "first", 7)
    .reserveEffect({ effectId: "second", class: "authoritative", payload: null })
    .reserveBudget({ effectId: "second", reservedMinor: 4 })
    .bindResource(binding)
    .setState(3)
    .scheduleWake({ atMs: 3, payload: null })
    .emitMessage({ recipient: "b", payload: null })
    .build();
  invalid(() => h.commit(t), "reservedMinor", 4);
  assertEquals(h.snapshot, { actorId: "a", version: 0, state: 0 });
  assertEquals([h.log, h.wakes, h.outbox, h.effects, h.resources], [[], [], [], [], []]);
  assertEquals(h.budget.reservedMinor, 0);
  assert(!h.commit(hold(0, "first", 10).build()).replay);
});

test("clock fires due wakes once in stable deadline order", () => {
  const h = harness();
  h.commit(
    propose()
      .scheduleWake({ atMs: 3, payload: 1 })
      .scheduleWake({ atMs: 2, payload: 2 })
      .scheduleWake({ atMs: 3, payload: 3 })
      .build(),
  );
  assertEquals(h.advanceClockAndFireWakes(2), [{ atMs: 2, payload: 2 }]);
  assertEquals(h.advanceClockAndFireWakes(2), []);
  assertEquals(
    h.advanceClockAndFireWakes(4).map((w) => w.payload),
    [1, 3],
  );
  invalid(() => h.advanceClockAndFireWakes(1), "nowMs", 1);
});

test("K3 a different resource in the same scope preserves expired cleanup work", () => {
  const h = harness();
  h.commit(propose().bindResource(binding).build());
  h.advanceClockAndFireWakes(100);
  h.commit(
    propose(1, "next")
      .bindResource({ ...binding, resourceId: "tab2", expiresAtMs: 200 })
      .build(),
  );
  assertEquals(
    h.listUnreleasedResources().map((b) => [b.resourceId, b.generation]),
    [
      ["tab1", 1],
      ["tab2", 1],
    ],
  );
  h.commit(propose(2, "cleanup").releaseResource("tab1", "session", 1).build());
  assertEquals(
    h.listUnreleasedResources().map((b) => b.resourceId),
    ["tab2"],
  );
});

test("K3 resource generations fence stale cleanup across scope changes and release", () => {
  const h = harness();
  h.commit(propose().bindResource(binding).build());
  const replacement = { ...binding, bindingKey: "next", expiresAtMs: 200 };
  const replace = propose(1, "replace").bindResource(replacement).build();
  invalid(() => h.commit(replace), "resourceId", "tab1");
  h.advanceClockAndFireWakes(100);
  h.commit(replace);
  invalid(
    () => h.commit(propose(2, "late").releaseResource("tab1", "session", 1).build()),
    "generation",
    1,
  );
  invalid(
    () => h.commit(propose(2, "wrong").releaseResource("tab1", "session", 2).build()),
    "bindingKey",
    "session",
  );
  assertEquals(h.listUnreleasedResources(), [
    { ...replacement, generation: 2, released: false, ownerActorId: "a" },
  ]);
  const release = propose(2, "release").releaseResource("tab1", "next", 2).build();
  h.commit(release);
  assert(h.commit(release).replay);
  assertEquals(h.listUnreleasedResources(), []);
  assert(present(h.resources[0]).released);
  h.commit(propose(3, "rebind").bindResource(replacement).build());
  assertEquals(present(h.listUnreleasedResources()[0]).generation, 3);
});
