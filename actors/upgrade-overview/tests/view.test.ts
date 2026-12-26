import { test } from "bun:test";
import { assert, assertEquals } from "../../../tools/test-assert.ts";
import { decodeCommand, Refusal, type T_Answer } from "../contract.generated.ts";
import { view } from "../rules.ts";
import worker from "../worker.ts";

const filters = { machines: null, plugins: null, layers: null, drift_status: null };
const query = {
  compact: false,
  status: "all",
  filters,
  include_operations: false,
  operations_limit: null,
  operations_window: null,
};
const base = {
  generated_at_ms: 10,
  query,
  component_release: "fixture",
  controller_version: "1",
  convergence_freeze: { frozen: false, reason: null, frozen_at_ms: null },
  desired_manifest_errors: { components: null, plugins: null },
  catalog: [],
  enabled: [],
  desired: [],
  loaded_at_ms: 1,
  machines: [],
  fences: [],
  history: [],
  unresolved: [],
  unresolved_total: 0,
  trailing: [],
};
function answer(fact: unknown): T_Answer {
  const command = decodeCommand({ nowMs: 20, facts: [fact] });
  if (command instanceof Refusal) throw new Error("fixture rejected");
  const before = JSON.stringify(command);
  const result = view(command);
  if (result instanceof Refusal) throw new Error("answer rejected");
  assertEquals(JSON.stringify(command), before);
  return result;
}
function digest(c: string) {
  return "sha256:" + c.repeat(64);
}
function release(plugin_id: string) {
  return {
    plugin_id,
    plugin_kind: "agent_provider",
    plugin_version: "2.0.0",
    publisher: "fixture",
    ready: true,
    artifact_digest: digest("a"),
    min_plugin_sdk: null,
    supported_platforms: [{ os: "linux", architecture: "x86_64" }],
  };
}
function operation(i: number) {
  return {
    kind: "install",
    operation_id: "operation-" + i,
    machine_id: "m0",
    plugin_id: "plugin-0",
    target_version: "2.0.0",
    generation_digest: digest("b"),
    phase: i === 0 ? "needs_attention" : "installing",
    terminal: false,
    needs_attention: i === 0,
    initiator: "self",
    problem: i === 0 ? "interrupted" : null,
    created_at_ms: 100 + i,
    updated_at_ms: 1000 - i,
  };
}
const ids = Array.from({ length: 13 }, (_, i) => "plugin-" + i);
const kinds = [
  "machine_host",
  "acp_runtime",
  "code_adapter",
  "zed_server",
  "zed_adapter",
  "managed_node",
];
function machine(m: number) {
  const id = "m" + m;
  return {
    id,
    display_name: id,
    platform: "linux",
    architecture: "x86_64",
    local: false,
    status: "online",
    connected: true,
    plugin_lifecycle: "managed",
    plugin_sdk: null,
    active_sessions: 3,
    components: kinds.map((kind) => ({
      id: { kind },
      state: "active",
      version: "3.10.14",
      generation: "worker-generation",
      digest: digest("a"),
      rollback_generation: "prior",
      active_leases: 0,
      superseded: false,
    })),
    convergence: [
      {
        id: { kind: "acp_runtime" },
        state: m === 1 ? "blocked" : "draining",
        attempts: 2,
        detail: "leased worker generation",
      },
    ],
    pending_updates: [{ kind: "managed_node" }],
    declared: ids,
    plugins: ids
      .map((plugin_id, p) => ({
        plugin_id,
        plugin_kind: "agent_provider",
        plugin_version: (p >= 5 && p < 10) || p === 11 ? "1.0.0" : "2.0.0",
        generation_digest: digest(p === 10 && m === 0 ? "b" : "a"),
        state: p === 12 && m === 2 ? "failed" : "active",
        active_session_leases: p === 9 ? 2 : 0,
      }))
      .filter((_, p) => p !== 4 || m !== 1),
    observations: ids.map((plugin_id, p) => ({
      plugin_id,
      plan:
        p === 4 && m === 1
          ? "install"
          : p === 9
            ? "leases"
            : (p >= 5 && p < 9) || p === 11
              ? "upgrade"
              : "none",
      admission: p === 11 && m === 3 ? "incompatible" : "ready",
    })),
  };
}
function fleet() {
  const machines = [0, 1, 2, 3].map(machine);
  const trailing = machines.flatMap((m) =>
    Array.from({ length: 5 }, (_, i) => ({
      session_id: m.id + "-" + i,
      title: "sample",
      machine_id: m.id,
      provider: "plugin-0",
      from_version: "1",
      to_version: "2",
      from_digest: digest("a"),
      to_digest: digest("b"),
      status: i % 2 === 0 ? "busy" : "running",
      when_idle: true,
      on_open: false,
    })),
  );
  return {
    ...base,
    machines,
    catalog: ids.map(release),
    trailing,
    unresolved: Array.from({ length: 12 }, (_, i) => operation(i)),
    fences: [0, 1].map((i) => ({
      machine_id: "m" + i,
      plugin_id: "plugin-0",
      state: "needs_reconcile",
    })),
  };
}

test("Rust fleet fixture preserves full counts before filters, compact limits and priority trimming", () => {
  const f = fleet();
  const full = answer(f);
  assertEquals(
    full.machines.map((m) => [m.plugins.length, m.components.length]),
    Array.from({ length: 4 }, () => [13, 6]),
  );
  assertEquals(full.catalog_plugins?.length, 13);
  assertEquals(full.trailing_sessions.items.length, 20);
  assertEquals(full.summary, {
    machines_total: 4,
    machines_online: 4,
    plugins_outdated: 19,
    plugins_missing: 1,
    plugins_extra: 0,
    components_attention: 8,
    blocked: 6,
    draining: 7,
    requires_reconciliation: 2,
    operations_attention: 14,
    unresolved_operations: 12,
    trailing_sessions: 20,
  });
  const small = answer({ ...f, query: { ...query, compact: true, status: "attention" } });
  assertEquals(small.summary, full.summary);
  assert(new TextEncoder().encode(JSON.stringify(small)).length <= 10240);
  assertEquals(small.catalog_plugins, undefined);
  assertEquals(small.operations, undefined);
  assertEquals(small.machines.length, 4);
  const rows = small.machines.flatMap((m) => m.plugins);
  assertEquals(rows.filter((p) => p.requires_reconciliation).length, 2);
  assert(rows.every((p) => p.drift_status !== "current" || p.requires_reconciliation));
  assert(rows.some((p) => p.drift_status === "sdk_incompatible"));
  assert(rows.some((p) => p.drift_status === "digest_mismatch"));
  assert(rows.every((p) => (p.generation_digest?.length ?? 0) <= 12));
  assertEquals(small.trailing_sessions.total, 20);
  assert(small.omitted.trailing_sessions >= 15 && small.omitted.plugins > 0);
  assert(
    small.unresolved_operations.length <= 10 &&
      small.unresolved_operations.some((o) => o.needs_attention),
  );
  assert(small.truncated);
});

test("missing fence survives a plugin-only filter while fleet totals include hidden machines", () => {
  const f = fleet();
  const result = answer({
    ...f,
    fences: [...f.fences, { machine_id: "m0", plugin_id: "absent", state: "needs_reconcile" }],
    query: {
      ...query,
      filters: {
        ...filters,
        layers: ["plugins"],
        machines: ["m0"],
        plugins: ["absent"],
        drift_status: ["unmanaged"],
      },
    },
  });
  assertEquals(result.summary.operations_attention, 15);
  assertEquals(result.summary.machines_total, 4);
  assertEquals(result.summary.trailing_sessions, 20);
  assertEquals(result.trailing_sessions.total, 0);
  assertEquals(result.unresolved_operations, []);
  assertEquals(result.machines.length, 1);
  assertEquals(result.machines[0]?.components, []);
  assertEquals(result.machines[0]?.plugins, [
    {
      plugin_id: "absent",
      state: "missing",
      active_session_leases: 0,
      drift_status: "unmanaged",
      requires_reconciliation: true,
    },
  ]);
});

test("blocked slots and multi-byte headers fit even when machine headers have to go", () => {
  const result = answer({
    ...base,
    query: { ...query, compact: true },
    machines: Array.from({ length: 52 }, (_, i) => {
      const m = machine(i);
      return {
        ...m,
        display_name: "🦀".repeat(400),
        plugins: m.plugins.map((p) => ({ ...p, state: "failed" })),
      };
    }),
  });
  assert(new TextEncoder().encode(JSON.stringify(result)).length <= 10240);
  assertEquals(result.summary.machines_total, 52);
  assert(result.omitted.machines > 0);
  assertEquals(result.machines.length + result.omitted.machines, 52);
  assertEquals(result.machines[0]?.display_name, "🦀".repeat(80) + "…");
});

test("compact operation history trims only a suffix and uses the last retained host cursor", () => {
  const history = Array.from({ length: 50 }, (_, i) => ({
    row: {
      ...operation(i + 1),
      terminal: i % 2 === 0,
      phase: i % 2 === 0 ? "completed" : "installing",
    },
    cursor: "next-" + i,
  }));
  const result = answer({
    ...base,
    query: {
      ...query,
      compact: true,
      include_operations: true,
      operations_limit: 50,
      operations_window: { from_ms: 0, to_ms: 200, source: "retained", range: null },
      filters: { ...filters, layers: ["operations"] },
    },
    history,
  });
  const rows = result.operations ?? [];
  assert(rows.length > 0 && rows.length < 50);
  assertEquals(
    rows.map((r) => r.created_at_ms),
    history
      .toReversed()
      .slice(0, rows.length)
      .map((x) => x.row.created_at_ms),
  );
  assertEquals(result.operations_next_cursor, "next-" + (50 - rows.length));
  assertEquals(result.omitted.operations, 50 - rows.length);
  assert(result.next_hint !== undefined);
});

test("view rejects unknown private fields, fractional counts, oversized bodies and actor envelopes", async () => {
  const post = async (body: unknown) =>
    worker.fetch(
      new Request("https://view.invalid/view", { method: "POST", body: JSON.stringify(body) }),
    );
  const valid = { nowMs: 20, facts: [base] };
  const ok = await post(valid);
  assertEquals(ok.status, 200);
  assertEquals(await ok.json(), answer(base));
  for (const body of [
    { input: valid },
    { ...valid, facts: [{ ...base, owner: "hidden" }] },
    { ...valid, facts: [{ ...base, unresolved_total: 0.5 }] },
    { ...valid, facts: [base, base] },
  ]) {
    assertEquals((await post(body)).status, 422);
  }
  assertEquals((await post("x".repeat(1048576))).status, 413);
});

test("catalog readiness, platform, enabled publisher and missing signed components", () => {
  const r = release("plugin-0");
  const m = machine(0);
  const selected = answer({
    ...base,
    machines: [
      {
        ...m,
        components: m.components.map((c) => ({ ...c, superseded: c.id.kind === "zed_server" })),
      },
    ],
    catalog: [
      r,
      { ...r, plugin_version: "10.0", supported_platforms: [] },
      { ...r, plugin_version: "11", ready: false },
      release("other"),
    ],
    enabled: [
      { id: "plugin-0", version: "2.0.0", publisher: "fixture" },
      { id: "other", version: "2.0.0", publisher: "wrong" },
    ],
    desired: [
      { id: { kind: "provider_cli" }, version: "4" },
      { id: { kind: "zed_server" }, version: "3" },
    ],
  });
  assertEquals(selected.service.catalog_coverage, {
    total: 2,
    ready: 2,
    expected: 2,
    covered: 1,
    missing_plugin_ids: ["other"],
  });
  assertEquals(
    selected.catalog_plugins?.find((p) => p.plugin_id === "plugin-0")?.latest_ready_version,
    "10.0",
  );
  const row = selected.machines[0];
  assertEquals(row?.plugins.find((p) => p.plugin_id === "plugin-0")?.latest_ready_version, "2.0.0");
  assertEquals(
    row?.plugins.some((p) => p.plugin_id === "other"),
    false,
  );
  assertEquals(
    row?.components.some((c) => c.id.kind === "zed_server"),
    false,
  );
  assertEquals(row?.components.find((c) => c.id.kind === "provider_cli")?.update, {
    latest_version: "4",
    available: true,
    source: "signed Matrix manifest",
    installable: true,
    checked_at_ms: 1,
  });
  assertEquals(row?.active_acp_generation, "worker-generation");
});

test("history and unresolved operations use different immutable and live ordering", () => {
  const install = { ...operation(1), created_at_ms: 10, updated_at_ms: 20 };
  const uninstall = {
    ...install,
    kind: "uninstall",
    initiator: "host_operator",
    updated_at_ms: 10,
  };
  const newer = {
    ...operation(2),
    created_at_ms: 11,
    updated_at_ms: 12,
    initiator: "other_product",
  };
  const ops = [install, uninstall, newer];
  const result = answer({
    ...base,
    query: {
      ...query,
      include_operations: true,
      operations_limit: 2,
      operations_window: { from_ms: 0, to_ms: 200, source: "retained", range: null },
    },
    history: ops.map((row) => ({ row, cursor: row.initiator })),
    unresolved: ops,
    unresolved_total: 9,
  });
  assertEquals(result.operations, [newer, uninstall]);
  assertEquals(result.operations_next_cursor, "host_operator");
  assertEquals(result.unresolved_operations, [install, newer, uninstall]);
  assertEquals(result.omitted.operations, 7);
  assertEquals(result.summary.operations_attention, 9);
  assertEquals(result.summary.unresolved_operations, 9);
  assert(result.truncated);
});

test("compact trims scalar values and preserves pre-filter status and offer counts", () => {
  const title = "🚀".repeat(200);
  const trailing = ["starting", "busy", "running", "exited", "crashed", "interrupted"].map(
    (status, i) => ({
      session_id: String(i),
      title,
      machine_id: "m",
      provider: "test",
      from_version: "1",
      to_version: "2",
      from_digest: digest("b"),
      to_digest: digest("a"),
      status,
      when_idle: i % 2 === 0,
      on_open: false,
    }),
  );
  const result = answer({
    ...base,
    query: { ...query, compact: true },
    trailing,
    convergence_freeze: { frozen: true, reason: title, frozen_at_ms: 10 },
  });
  const { items, ...totals } = result.trailing_sessions;
  assertEquals(totals, { total: 6, busy: 2, idle: 1, exited: 1, other: 2, when_idle: 3 });
  assertEquals(items.length, 5);
  assertEquals(items[0]?.title, "🚀".repeat(96) + "…");
  assertEquals(items[0]?.from_digest, "b".repeat(12));
  assertEquals(result.service.convergence_freeze.reason, "🚀".repeat(160) + "…");
  assertEquals(result.omitted.trailing_sessions, 1);
});

test("a reconciliation fence overrides current and an in-progress fence overrides failure", () => {
  const m = machine(2);
  const result = answer({
    ...base,
    query: { ...query, status: "attention" },
    machines: [m],
    catalog: ids.map(release),
    fences: [
      { machine_id: m.id, plugin_id: "plugin-0", state: "needs_reconcile" },
      { machine_id: m.id, plugin_id: "plugin-12", state: "uninstalling" },
    ],
  });
  const rows = result.machines[0]?.plugins;
  assertEquals(rows?.[0]?.plugin_id, "plugin-0");
  assertEquals(rows?.[0]?.drift_status, "current");
  assertEquals(rows?.find((p) => p.plugin_id === "plugin-12")?.drift_status, "uninstalling");
  assertEquals(result.summary.blocked, 1);
  assertEquals(result.summary.operations_attention, 1);
});
