import { test } from "bun:test";
import assert from "node:assert/strict";
import { sameEffect, updatePresentation, type ShellUpdate } from "./resilienceModel";

test("all seven update states preserve a truthful action", () => {
  const cases = [
    ["downloading", "Reload when ready"],
    ["countdown", "Reload now"],
    ["held", "Reload"],
    ["manual", "Reload"],
    ["failed", "Retry"],
    ["rejected", "Try again"],
    ["native", "Restart app"],
  ] as const;
  for (const [phase, action] of cases)
    assert.equal(updatePresentation({ phase, version: "v4", reload() {} }).action, action);
  const update: ShellUpdate = {
    phase: "downloading",
    version: "v4",
    reload() {},
    requested: true,
    progress: 65,
  };
  assert.equal(updatePresentation(update).action, "Cancel");
  assert.match(updatePresentation(update).detail, /65%/);
  assert.equal(
    updatePresentation({ ...update, phase: "countdown", paused: true }).detail,
    "Paused",
  );
});
test("uncertain effect confirmation is fenced by exact identity", () => {
  const effect = { session: "s", method: "m", sequence: "1" };
  assert.equal(sameEffect(effect, { ...effect }), true);
  assert.equal(sameEffect(effect, null), false);
  for (const key of ["session", "method", "sequence"] as const)
    assert.equal(sameEffect(effect, { ...effect, [key]: "changed" }), false);
});

import { shellConnectionNotice } from "./resilienceModel";
import {
  presentedSyncPhase,
  SYNC_OUTAGE_NOTICE_FAILURES,
  SYNC_OUTAGE_NOTICE_MS,
  type SyncPhase,
  type SyncStatus,
} from "../../syncStatus";

function sync(phase: SyncPhase): SyncStatus {
  return {
    phase,
    since: 0,
    outageSince: 0,
    failures: SYNC_OUTAGE_NOTICE_FAILURES,
    outbox: { pending: 2, held: 0, sessions: [] },
    updateReady: false,
  };
}
test("connection presentation debounces brief outages and flashes recovery", () => {
  for (const phase of ["connecting", "offline", "unreachable", "waiting", "degraded"] as const) {
    const status = sync(phase);
    assert.equal(
      shellConnectionNotice(status, presentedSyncPhase(status, null, undefined, 100), 100),
      null,
    );
    const notice = shellConnectionNotice(
      status,
      presentedSyncPhase(status, null, undefined, SYNC_OUTAGE_NOTICE_MS),
      SYNC_OUTAGE_NOTICE_MS,
    );
    assert.equal(notice?.canRetry, true);
    assert.equal(
      notice?.tone,
      phase === "offline" || phase === "unreachable" ? "error" : "warning",
    );
  }
  assert.equal(shellConnectionNotice(sync("live"), "recovered", 2000)?.tone, "success");
  assert.equal(presentedSyncPhase(sync("live"), null, 1000, 3100), null);
});
test("stale authority is never offered silent reconnect", () => {
  const notice = shellConnectionNotice(sync("fenced"), "fenced", 2000);
  assert.equal(notice?.tone, "error");
  assert.equal(notice?.canRetry, false);
});
