import { test } from "bun:test";
import { assertEquals } from "../../../tools/test-assert.ts";
import { drift } from "../plugins.ts";

// src/upgrade_overview.rs parity_* cases. The CLI planner and admission
// probes belong to the host. Record their observations, never an action.
const cases = [
  ["active", "none", "ready", 0, "2.0.0", "a", "current"],
  ["active", "upgrade", "ready", 0, "1.0.0", "a", "update_available"],
  [undefined, "install", "ready", 0, "", "", "missing_desired"],
  ["missing", "install", "ready", 0, "2.0.0", "a", "missing_desired"],
  ["active", "remove", "ready", 0, "2.0.0", "a", "extra_undesired"],
  ["active", "ahead", "ready", 0, "3.0.0", "a", "ahead_of_catalog"],
  ["active", "leases", "ready", 3, "1.0.0", "a", "draining_leases"],
  ["active", "upgrade", "incompatible", 0, "1.0.0", "a", "sdk_incompatible"],
  [undefined, "install", "no_target", 0, "", "", "no_admission_target"],
  [undefined, "no_platform", "ready", 0, "", "", "no_platform_release"],
  ["active", "no_platform", "ready", 0, "2.0.0", "a", "no_platform_release"],
  ["active", "kept", "ready", 0, "2.0.0", "a", "unmanaged"],
  ["active", "none", "ready", 0, "2.0.0", "b", "digest_mismatch"],
  ["installing", "upgrade", "no_target", 0, "1.0.0", "a", "installing"],
  ["uninstalling", "upgrade", "no_target", 0, "1.0.0", "a", "uninstalling"],
  ["failed", "upgrade", "no_target", 0, "1.0.0", "a", "failed"],
  ["incompatible", "upgrade", "no_target", 0, "1.0.0", "a", "incompatible"],
] as const;
for (const [state, plan, admission, leases, version, digest, expected] of cases) {
  test("Rust parity " + expected + " " + String(state), () => {
    assertEquals(drift(state, plan, admission, leases, version, digest, "2.0.0", "a"), expected);
  });
}
