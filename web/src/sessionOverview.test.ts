import { test } from "bun:test";
import { assertEquals } from "../../tools/test-assert.ts";
import type { SessionMeta } from "./protocol";
import {
  mergeSessionOverview,
  type SessionInfoPayload,
  sessionOverviewSections,
  sessionOverviewStatus,
} from "./sessionOverview.ts";
import { readAppSource } from "./appSource.test.ts";

function info(overrides: Partial<SessionInfoPayload> = {}): SessionInfoPayload {
  return {
    id: "sess-1",
    provider: "codex",
    cwd: "/tmp/worktree/sess-1",
    title: "cowboy provider",
    status: "busy",
    event_count: 819,
    queue_count: 0,
    drafts_count: 3,
    ...overrides,
  };
}

function rowMap(
  payload: SessionInfoPayload,
  now?: number,
): Record<string, string> {
  return Object.fromEntries(
    sessionOverviewSections(payload, now).flatMap((section) =>
      section.rows.map((row) => [row.label, row.value])
    ),
  );
}

test("the place the new Matrix names wins over its live row", () => {
  const next_info = {
    account: "main",
    machine_id: "one",
    cwd: "/tree/n-1",
    workspace_source_path: "/src/demo",
  };
  const rows = rowMap(mergeSessionOverview(info({ next_info }), info({ machine_id: "local" })));
  assertEquals(rows.Machine, "one");
  assertEquals(rows.Checkout, "/src/demo");
  assertEquals(rows.Worktree, "/tree/n-1");
});

test("remote overview separates AI runtime from target and uses the target worktree", () => {
  const payload = info({
    machine_id: "ovh",
    cwd: "/runtime",
    workspace_source_path: "/home/draven/columbus",
    execution_binding: {
      schema: 1,
      runtime: { machine_id: "ovh", cwd: "/runtime" },
      environment: { machine_id: "hawk", protocol: 1 },
      workspace: { cwd: "/target/worktree" },
    },
  });
  const rows = rowMap(payload);
  assertEquals(rows.Mode, "Remote");
  assertEquals(rows["AI runtime"], "ovh");
  assertEquals(rows["Files and commands"], "hawk");
  assertEquals(rows.Worktree, "/target/worktree");
  assertEquals(rows.Checkout, "/home/draven/columbus");
  assertEquals(rows.Machine, undefined);
  const invalid = rowMap({ ...payload, execution_binding: null });
  assertEquals(invalid.Mode, undefined);
  assertEquals(invalid.Execution, "Environment unavailable");
  assertEquals(invalid.Worktree, "Execution environment unavailable");
});

test("session overview fills identity workspace activity and id", () => {
  const rows = rowMap(info({
    machine_id: "hawk",
    origin: "web",
    workspace_name: "Matrix",
    workspace_source_path: "/home/draven/columbus/projects/cowboy",
    cwd: "/home/draven/.local/state/cowboy-machine/worktrees/sess-1",
    provider_version: "0.4.2",
    context_used: 21_000,
    context_size: 353_400,
  }));
  assertEquals(rows.Title, "cowboy provider");
  assertEquals(rows.Status, "Running…");
  assertEquals(rows.Provider, "codex · 0.4.2");
  assertEquals(rows.Machine, "hawk");
  assertEquals(rows.Origin, "Matrix");
  assertEquals(rows.Project, "Matrix");
  assertEquals(
    rows.Checkout,
    "/home/draven/columbus/projects/cowboy",
  );
  assertEquals(
    rows.Worktree,
    "/home/draven/.local/state/cowboy-machine/worktrees/sess-1",
  );
  assertEquals(rows.Directory, undefined);
  assertEquals(rows.Context, "21,000 / 353,400 · 6%");
  assertEquals(rows.Events, "819");
  assertEquals(rows.Queued, "0");
  assertEquals(rows.Drafts, "3");
  assertEquals(rows["Session ID"], "sess-1");
  assertEquals(rows["Next draft"], undefined);
});

test("session overview keeps a single directory when checkout is the cwd", () => {
  const rows = rowMap(info({
    workspace_source_path: "/tmp/worktree/sess-1",
  }));
  assertEquals(rows.Directory, "/tmp/worktree/sess-1");
  assertEquals(rows.Checkout, undefined);
  assertEquals(rows.Worktree, undefined);
  assertEquals(rows.Project, "Not recorded");
  assertEquals(rows.Machine, "local");
  assertEquals(rows.Origin, "External");
  assertEquals(rows.Context, "Not reported");
});

test("session overview status reports lifecycle and manual queue pause", () => {
  assertEquals(sessionOverviewStatus(info()), "Running…");
  assertEquals(
    sessionOverviewStatus(info({ paused: true })),
    "Running… · Queue paused",
  );
  assertEquals(
    sessionOverviewStatus(info({
      status: "running",
      paused: true,
    })),
    "Live · Queue paused",
  );
});

test("system sessions get an explicit kind row", () => {
  const rows = rowMap(info({ system: true, status: "running" }));
  assertEquals(rows.Kind, "System");
  assertEquals(rows.Status, "Live");
});

test("next scheduled draft uses the compact English fire label", () => {
  const now = new Date(2026, 7, 20, 19, 15).getTime();
  const fire = new Date(2026, 7, 20, 20, 0).getTime();
  const rows = rowMap(info({ next_schedule_ms: fire }), now);
  assertEquals(rows["Next draft"], "Today 20:00 · in 45m");
});

test("merge keeps HTTP counts and takes live status context", () => {
  const live: SessionMeta = {
    id: "sess-1",
    provider: "codex",
    cwd: "/tmp/worktree/sess-1",
    title: "renamed",
    status: "running",
    paused: true,
    context_used: 80,
    context_size: 100,
  };
  const merged = mergeSessionOverview(
    info({ event_count: 819, queue_count: 2, drafts_count: 3 }),
    live,
  );
  assertEquals(merged.title, "renamed");
  assertEquals(merged.status, "running");
  assertEquals(merged.paused, true);
  assertEquals(merged.event_count, 819);
  assertEquals(merged.queue_count, 2);
  assertEquals(merged.drafts_count, 3);
  assertEquals(merged.context_used, 80);
});

const appSource = await readAppSource();

test("session info surfaces render the shared overview sections", () => {
  assertEquals(appSource.includes("sessionOverviewSections("), true);
  assertEquals(appSource.includes("mergeSessionOverview("), true);
  assertEquals(
    appSource.includes('<InfoRow k="Directory" v={info.cwd} />'),
    false,
  );
});

test("a session on several models lists each model's usage; one model adds nothing", () => {
  const usage = (rows: unknown[]): SessionInfoPayload["usage"] => ({
    used: 50_000,
    size: 200_000,
    observed_at_ms: 1,
    raw: { _meta: { "_claude/model": "claude-opus-4-5" }, _cowboy: { modelUsage: rows } },
  });
  const both = rowMap(info({
    context_used: 50_000,
    context_size: 200_000,
    usage: usage([
      { model: "claude-haiku-4-5", totalTokens: 9_000, turns: 2 },
      { model: "claude-opus-4-5", totalTokens: 1_250_000, turns: 3 },
    ]),
  }));
  assertEquals(both["Opus 4.5"], "1.3M tokens · 3 turns");
  assertEquals(both["Haiku 4.5"], "9k tokens · 2 turns");
  assertEquals(both.Context, "50,000 / 200,000 · 25% · Opus 4.5");
  const labels = sessionOverviewSections(info({
    usage: usage([
      { model: "claude-haiku-4-5", totalTokens: 9_000, turns: 2 },
      { model: "claude-opus-4-5", totalTokens: 1_250_000, turns: 3 },
    ]),
  })).find((section) => section.key === "activity")?.rows.map((row) => row.label);
  assertEquals(labels?.slice(0, 3), ["Context", "Opus 4.5", "Haiku 4.5"]);
  const one = rowMap(info({
    context_used: 50_000,
    context_size: 200_000,
    usage: usage([{ model: "claude-opus-4-5", totalTokens: 10, turns: 1 }]),
  }));
  assertEquals(one["Opus 4.5"], undefined);
  assertEquals(one.Context, "50,000 / 200,000 · 25%");
});

test("the overview shows a reading a compaction left as history as unknown", () => {
  const usage = { used: 94_000, size: 200_000, raw: null, observed_at_ms: 1 };
  const reading = { context_used: 94_000, context_size: 200_000 };
  assertEquals(rowMap(info({ ...reading, usage })).Context, "94,000 / 200,000 · 47%");
  assertEquals(
    rowMap(info({ ...reading, usage: { ...usage, compacted_at_ms: 2 } })).Context,
    "Unknown · Compacted · updates after the next reply",
  );
});
