import { test } from "bun:test";
import { assertEquals } from "../../tools/test-assert.ts";
import type { SessionMeta } from "./protocol";
import {
  sessionDisplayDirectory,
  sessionListProjectLabel,
  sessionProjectDirectory,
  sessionProjectLabel,
} from "./sessionProject";

function session(overrides: Partial<SessionMeta> = {}): SessionMeta {
  return {
    id: "sess-1",
    provider: "codex",
    cwd: "/tmp/worktree/sess-1",
    title: "Session",
    status: "running",
    ...overrides,
  };
}

test("session project prefers persisted workspace display name", () => {
  assertEquals(
    sessionProjectLabel(session({
      workspace_id: "cowboy",
      workspace_name: "Matrix",
      workspace_source_path: "/home/draven/columbus/projects/cowboy",
    })),
    "Matrix",
  );
});

test("session list uses project identity across machine worktrees", () => {
  assertEquals(
    sessionListProjectLabel(session({
      workspace_name: "Matrix",
      cwd: "/home/draven/.local/state/cowboy-machine/worktrees/sess-1",
    })),
    "Matrix",
  );
  assertEquals(
    sessionListProjectLabel(session({ workspace_id: "columbus" })),
    "columbus",
  );
});

test("legacy session list context is compact and does not expose generated task ids", () => {
  for (const name of ["columbus", "acme"]) {
    assertEquals(
      sessionListProjectLabel(session({ cwd: `/home/draven/${name}/` })),
      name,
    );
  }
  assertEquals(
    sessionListProjectLabel(session({
      cwd: "/home/draven/.local/state/cowboy-machine/worktrees/sess-1",
    })),
    "Project not recorded",
  );
  assertEquals(
    sessionListProjectLabel(session({ cwd: "/" })),
    "Project not recorded",
  );
});

test("session project survives an isolated session cwd", () => {
  assertEquals(
    sessionProjectLabel(session({
      workspace_id: "blackpearl",
      workspace_source_path: "/home/draven/columbus/projects/blackpearl",
    })),
    "blackpearl",
  );
});

test("session project preserves legacy stable-checkout fallback", () => {
  assertEquals(
    sessionProjectLabel(session({
      cwd: "/home/draven/columbus/projects/carrack/main",
    })),
    "carrack",
  );
  assertEquals(sessionProjectLabel(session()), null);
});

test("session list shows the selected source directory instead of its worktree", () => {
  assertEquals(
    sessionDisplayDirectory(session({
      workspace_source_path: "/home/draven/columbus/projects/cowboy",
      cwd: "/home/draven/.local/state/cowboy-machine/worktrees/sess-1",
    })),
    "/home/draven/columbus/projects/cowboy",
  );
  assertEquals(sessionDisplayDirectory(session()), "/tmp/worktree/sess-1");
});

test("repository project path never falls back to the session worktree", () => {
  const isolated = session({
    workspace_source_path: "/home/draven/columbus/projects/cowboy",
    cwd: "/home/draven/.local/state/cowboy-machine/worktrees/sess-1",
  });
  assertEquals(
    sessionProjectDirectory(
      isolated,
      "/home/draven/columbus/projects/cowboy/main",
    ),
    "/home/draven/columbus/projects/cowboy/main",
  );
  assertEquals(
    sessionProjectDirectory(isolated),
    "/home/draven/columbus/projects/cowboy",
  );
  assertEquals(sessionProjectDirectory(session()), null);
});
