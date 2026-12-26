import { test } from "bun:test";
import { assertEquals } from "../../../tools/test-assert.ts";
import type { SessionMeta } from "../protocol";
import {
  childBucket,
  groupSessionChildren,
  sidebarDescendantCount,
  sidebarParentId,
  childRelation,
  sessionTrashSubject,
  trashedDescendantCount,
  summarizeSessionChildren,
  visibleSessionChildren,
} from "./sessionChildGroups";

function session(id: string, fields: Partial<SessionMeta> = {}): SessionMeta {
  return { id, provider: "codex", cwd: "/tmp", title: id, status: "running", ...fields };
}

test("surviving roots flatten descendants, hoist orphans and cycles, and respect detach and folders", () => {
  const sessions = [
    session("root"),
    session("a", { parent_session_id: "root" }),
    session("b", { forked_from: "a" }),
    session("orphan", { parent_session_id: "missing" }),
    session("x", { forked_from: "y" }),
    session("y", { forked_from: "x" }),
    session("detached", { forked_from: "root", sidebar_detached: true }),
    session("elsewhere", { parent_session_id: "root" }),
  ];
  const folders = new Map(sessions.map((s) => [s.id, s.id === "elsewhere" ? "folder" : null]));
  assertEquals(
    [...groupSessionChildren(sessions, folders).parentOf],
    [
      ["a", "root"],
      ["b", "root"],
    ],
  );
  // With explicit placements known, unplaced children stay folded even if their
  // auto-derived project folder differs from the parent; only an explicit child
  // placement splits the child out.
  assertEquals(
    [...groupSessionChildren(sessions, folders, new Set(), {}).parentOf],
    [
      ["a", "root"],
      ["b", "root"],
      ["elsewhere", "root"],
    ],
  );
  assertEquals(
    [...groupSessionChildren(sessions, folders, new Set(), { elsewhere: "folder" }).parentOf],
    [
      ["a", "root"],
      ["b", "root"],
    ],
  );
});

test("stable buckets retain urgent and active children and reveal the selected idle child", () => {
  const root = session("root");
  const children = [
    session("idle"),
    session("busy", { status: "busy" }),
    session("question", { attention: { approvals: 0, questions: 1 } }),
    session("call"),
    session("starting", { status: "starting" }),
    session("idle2"),
    session("idle3"),
    session("idle4"),
  ].map((child) => ({ ...child, parent_session_id: root.id }));
  const calls = new Set(["call"]);
  const grouped = groupSessionChildren([root, ...children], new Map(), calls).childrenByParent.get(
    root.id,
  )!;
  assertEquals(
    grouped.map((child) => child.id),
    ["busy", "question", "starting", "call", "idle", "idle2", "idle3", "idle4"],
  );
  const visible = visibleSessionChildren(grouped, calls, false, "idle4");
  assertEquals(
    visible.visible.map((child) => child.id),
    ["busy", "question", "starting", "call", "idle", "idle4"],
  );
  assertEquals(visible.hiddenCount, 2);
});

test("working children outrank newer errors, with stable recency ordering and distinct summary counts", () => {
  const children = [
    session("error", { status: "crashed", created_at_ms: 100 }),
    session("idle", { created_at_ms: 200 }),
    session("busy", { status: "busy", created_at_ms: 1 }),
    session("background", { background_tasks: 1, created_at_ms: 3 }),
    session("approval", { attention: { approvals: 1, questions: 0 }, created_at_ms: 3 }),
    session("interrupted", { status: "interrupted", created_at_ms: 90 }),
    session("other", { attention: { approvals: 0, questions: 0, other: 1 } }),
    session("starting", { status: "starting", created_at_ms: 4 }),
    session("busy-call", { status: "busy", created_at_ms: 5 }),
  ].map((child) => ({ ...child, parent_session_id: "root" }));
  const calls = new Set(["busy-call"]);
  const expected = [
    "busy-call",
    "starting",
    "background",
    "approval",
    "busy",
    "error",
    "interrupted",
    "other",
    "idle",
  ];
  const grouped = groupSessionChildren(
    [session("root"), ...children],
    new Map(),
    calls,
  ).childrenByParent.get("root")!;
  assertEquals(
    grouped.map((child) => child.id),
    expected,
  );
  assertEquals(summarizeSessionChildren(grouped, calls), {
    tasks: 9,
    forks: 0,
    active: 5,
    attention: 3,
  });
  assertEquals(
    visibleSessionChildren(children, calls, false).visible.map((child) => child.id),
    expected.slice(0, 8),
  );
});

test("passive-only children belong to the idle bucket", () => {
  for (const [passive, bucket] of [[0, 0], [1, 0], [2, 2]] as const) {
    assertEquals(childBucket(session("child", {
      background_tasks: 2, passive_background_tasks: passive,
    }), new Set()), bucket);
  }
});

test("failed first launches follow completed tasks and never consume urgent slots", () => {
  const children = [
    session("failed", {
      status: "crashed",
      startup_failed: true,
      created_at_ms: 100,
      attention: { approvals: 1, questions: 1, other: 1 },
    }),
    session("crashed", { status: "crashed", created_at_ms: 1 }),
    ...Array.from({ length: 5 }, (_, i) =>
      session(`done-${i}`, { status: "exited", created_at_ms: i + 2 }),
    ),
  ].map((child) => ({ ...child, parent_session_id: "root" }));
  const calls = new Set(["failed"]);
  const ordered = groupSessionChildren([session("root"), ...children], new Map(), calls)
    .childrenByParent.get("root")!;
  assertEquals(ordered.map((child) => child.id), [
    "crashed", "done-4", "done-3", "done-2", "done-1", "done-0", "failed",
  ]);
  assertEquals(childBucket(children[0]!, calls), 3);
  assertEquals(childBucket(children[1]!, calls), 1);
  assertEquals(summarizeSessionChildren(ordered, calls), { tasks: 7, forks: 0, active: 0, attention: 1 });
  assertEquals(visibleSessionChildren(children, calls, false).visible.map((child) => child.id),
    ordered.slice(0, 5).map((child) => child.id));
  const selected = visibleSessionChildren(children, calls, false, "failed");
  assertEquals(selected.hiddenCount, 1);
  assertEquals(selected.visible.at(-1)?.id, "failed");
  assertEquals(visibleSessionChildren(children, calls, true).visible.at(-1)?.id, "failed");

  // Once the Controller clears the projection, real crashes retain their
  // normal place and attention semantics.
  assertEquals(childBucket(session("retried", { status: "crashed" }), new Set()), 1);
});


test("fold under the server-resolved Replace parent even when original sources are hidden or purged", () => {
  const sessions = [
    session("old", { trashed_at_ms: 1 }),
    session("current", { continued_from: "purged" }),
    session("delegated", {
      parent_session_id: "old", sidebar_parent_id: "current", parent_relation: "delegation",
    }),
    session("fork", { forked_from: "purged", sidebar_parent_id: "current" }),
    session("nested", { parent_session_id: "delegated" }),
    session("detached", { parent_session_id: "old", sidebar_parent_id: "current", sidebar_detached: true }),
    session("foreign", { parent_session_id: "current", owner_user_id: "other" }),
    session("managed", { parent_session_id: "current", execution_binding: { schema: 1, phase: "managed_child", parent_session_id: "current" } }),
    session("trigger", { parent_session_id: "current", origin: "api", title: "[External Intake: fixture]" }),
    session("filed-away", { parent_session_id: "current" }),
  ];
  const folders = {
    folders: [{ id: "elsewhere", name: "Elsewhere", parent: null, position: 0, project: null }],
    placement: { "filed-away": "elsewhere" },
  };
  const folderOf = new Map(sessions.map((s) => [s.id, s.id === "filed-away" ? "elsewhere" : null]));
  assertEquals([...groupSessionChildren(sessions, folderOf, new Set(), folders.placement).parentOf], [
    ["delegated", "current"], ["fork", "current"], ["nested", "current"],
  ]);
  assertEquals(sidebarDescendantCount("current", sessions, folders), 3);
  assertEquals(sidebarDescendantCount("delegated", sessions, folders), 1);
  assertEquals(sidebarDescendantCount("old", sessions, folders), 0);
  assertEquals(sidebarParentId(sessions[2]), "current");
  assertEquals(childRelation(sessions[2]!), "delegation");
  assertEquals(childRelation(sessions[3]!), "forked");
  assertEquals(sessionTrashSubject("Current", 3), "“Current” and its 3 sub-sessions");
  assertEquals(sessionTrashSubject("Current", 1), "“Current” and its 1 sub-session");

  // Once the original is restored the controller drops the override.
  const restored = sessions.map((s) => s.id === "old"
    ? session("old")
    : s.id === "delegated"
      ? session("delegated", { parent_session_id: "old", parent_relation: "delegation" })
      : s);
  assertEquals(sidebarDescendantCount("old", restored, folders), 2);
});

test("Trash confirmation counts only still-trashed original batch members", () => {
  const root = session("root", { trashed_at_ms: 8 });
  const members = [
    session("with", { trashed_at_ms: 8, trashed_with: "root" }),
    session("independent", { parent_session_id: "root", trashed_at_ms: 8 }),
    session("restored", { parent_session_id: "root" }),
    session("foreign", { owner_user_id: "other", trashed_at_ms: 8, trashed_with: "root" }),
  ];
  assertEquals(trashedDescendantCount(root, [root, ...members]), 1);
});


test("detaching a group preserves its own nested sub-sessions on both surfaces", () => {
  const sessions = [
    session("old"),
    session("detached", { parent_session_id: "old", sidebar_detached: true }),
    session("child", { parent_session_id: "detached" }),
  ];
  const folders = { folders: [], placement: {} };
  assertEquals([...groupSessionChildren(sessions, new Map()).parentOf], [["child", "detached"]]);
  assertEquals(sidebarDescendantCount("old", sessions, folders), 0);
  assertEquals(sidebarDescendantCount("detached", sessions, folders), 1);
});

test("display-only rows stay folded through live updates without joining the Trash group", () => {
  const folders = {
    folders: [{ id: "work", name: "Work", parent: null, position: 0, project: null }],
    placement: { child: "work" },
  };
  const folderOf = new Map([["root", null], ["child", "work"]]);
  for (const status of ["starting", "busy", "running", "busy"] as const) {
    const child = session("child", { origin: "api", sidebar_parent_id: "root", status });
    const sessions = [session("root"), child];
    for (const placement of [undefined, folders.placement]) {
      const grouped = groupSessionChildren(sessions, folderOf, new Set(), placement);
      assertEquals(grouped.parentOf.get("child"), "root");
      assertEquals(grouped.childrenByParent.get("root"), [child]);
    }
    assertEquals(sidebarDescendantCount("root", sessions, { folders: [], placement: {} }), 0);
    assertEquals(summarizeSessionChildren([child], new Set()).forks, 0);
  }
});
