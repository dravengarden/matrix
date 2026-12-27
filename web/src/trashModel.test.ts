import { test } from "bun:test";
import { assertEquals } from "../../tools/test-assert.ts";
import type { SessionMeta } from "./protocol";
import type { DraftMetadata } from "./documents/model";
import type { SessionFolder, SessionFoldersValue } from "./sessionFolders";
import { effectiveSessionFolder } from "./sessionFolders";
import { sidebarDescendantCount } from "./sessions/sessionChildGroups";
import {
  buildTrashTree,
  DAY_MS,
  emptiableTrash,
  folderDeletePlan,
  formatTrashRemaining,
  isPinnedTrashRefusal,
  liveDrafts,
  liveFolderView,
  sessionForPermanentDeleteFallback,
  sessionIsWorking,
  splitTrashedSessions,
  TRASH_ROOT_KEY,
  trashRowKey,
} from "./trashModel";

function session(id: string, extra: Partial<SessionMeta> = {}): SessionMeta {
  return { id, title: id, provider: "codex", cwd: "/tmp", status: "running", ...extra } as SessionMeta;
}

function folder(id: string, parent: string | null, extra: Partial<SessionFolder> = {}): SessionFolder {
  return { id, name: id.toUpperCase(), parent, position: 0, project: null, ...extra };
}

function draft(id: string, parent: string | null, deleted = false, extra: Partial<DraftMetadata> = {}): DraftMetadata {
  return { id, title: id, kind: "document", parent_id: parent, deleted, updated_at_ms: 1_500, ...extra } as DraftMetadata;
}

const value: SessionFoldersValue = {
  folders: [
    folder("live", null),
    folder("gone", "live", { trashed_at_ms: 2_000 }),
    folder("child", "gone", { trashed_at_ms: 2_000 }),
    folder("bound", null, { project: "cowboy", trashed_at_ms: 1_000 }),
  ],
  placement: { a: "gone", b: "child", c: "live" },
};

test("live surfaces lose trashed folders, their placements and project bindings", () => {
  const live = liveFolderView(value);
  assertEquals(live.folders.map((entry) => entry.id), ["live"]);
  assertEquals(live.placement, { c: "live" });
  // A trashed folder bound to a project files nothing.
  assertEquals(effectiveSessionFolder(session("x", { workspace_name: "cowboy" }), value), null);
  const unchanged: SessionFoldersValue = { folders: [folder("f", null)], placement: {} };
  assertEquals(liveFolderView(unchanged) === unchanged, true);
});

test("sessions and Drafts split between the live tree and Trash", () => {
  const { live, trashed } = splitTrashedSessions([session("a", { trashed_at_ms: 1 }), session("c")]);
  assertEquals(live.map((entry) => entry.id), ["c"]);
  assertEquals(trashed.map((entry) => entry.id), ["a"]);
  assertEquals(
    liveDrafts([draft("in-trash", "gone"), draft("deleted", null, true), draft("kept", "live")], value)
      .map((entry) => entry.id),
    ["kept"],
  );
});

test("Trash keeps the deleted structure, newest entry first", () => {
  const trashed = [
    session("a", { trashed_at_ms: 2_000 }),
    session("b", { trashed_at_ms: 2_000 }),
    session("loose", { trashed_at_ms: 3_000 }),
  ];
  const closed = buildTrashTree(trashed, value, [draft("d", "gone")], new Set(), 30);
  // Top level: the loose session (newest), then the folder deleted at 2000,
  // then the older bound folder. The child folder stays inside "gone".
  assertEquals(closed.rows.map((row) => row.key), [
    trashRowKey("session", "loose"),
    trashRowKey("folder", "gone"),
    trashRowKey("folder", "bound"),
  ]);
  assertEquals(closed.entries, 3);
  const gone = closed.rows[1];
  assertEquals(gone?.kind === "trash-folder" ? [gone.itemCount, gone.origin] : null, [3, "Global › LIVE"]);
  assertEquals(closed.rows[0]?.origin, "Global");
  assertEquals(closed.soonest, 1_000 + 30 * DAY_MS);

  const open = buildTrashTree(
    trashed,
    value,
    [draft("d", "gone")],
    new Set([trashRowKey("folder", "gone"), trashRowKey("folder", "child")]),
    30,
  );
  assertEquals(open.rows.map((row) => `${row.key}@${String(row.depth)}`), [
    "trash:session:loose@0",
    "trash:folder:gone@0",
    "trash:folder:child@1",
    "trash:session:b@2",
    "trash:session:a@1",
    "trash:draft:d@1",
    "trash:folder:bound@0",
  ]);
  assertEquals(TRASH_ROOT_KEY.startsWith("trash:"), true);
});

test("a kept session has no deadline, and Empty Trash leaves it with its folder", () => {
  const trashed = [
    session("b", { trashed_at_ms: 2_000, trash_kept: true }),
    session("loose", { trashed_at_ms: 3_000 }),
    session("early", { trashed_at_ms: 500, trash_kept: true }),
  ];
  const tree = buildTrashTree(trashed, value, [draft("d", "gone"), draft("e", "bound")], new Set(), 30);
  assertEquals(tree.soonest, 1_000 + 30 * DAY_MS);
  const goes = emptiableTrash(tree, value);
  assertEquals(goes.sessions.map((item) => item.id), ["loose"]);
  assertEquals(goes.folders.map((item) => item.id), ["bound"]);
  assertEquals(goes.drafts.map((item) => item.id), ["e"]);
  const none = buildTrashTree([session("loose", { trashed_at_ms: 3_000 })], value, [], new Set(), 30);
  assertEquals(emptiableTrash(none, value), none);
});

test("deleting a folder plans every session and Draft below it", () => {
  const tree: SessionFoldersValue = {
    folders: [folder("f", null, { project: "cowboy" }), folder("g", "f")],
    placement: { filed: "g", out: "" },
  };
  const plan = folderDeletePlan(
    "f",
    [
      session("filed"),
      session("bound", { workspace_name: "cowboy", status: "busy" }),
      session("out", { workspace_name: "cowboy" }),
    ],
    tree,
    [draft("d", "g"), draft("old", "g", true)],
  );
  assertEquals(plan.sessions.map((entry) => [entry.session.id, entry.path, entry.working]), [
    ["filed", "F › G", false],
    ["bound", "F", true],
  ]);
  assertEquals(plan.drafts.map((entry) => entry.draft.id), ["d"]);
  assertEquals(plan.subfolders, 1);
});

test("countdowns read in the coarsest whole unit", () => {
  assertEquals(formatTrashRemaining(30_000), "<1m");
  assertEquals(formatTrashRemaining(5 * 60_000), "5m");
  assertEquals(formatTrashRemaining(5 * 3_600_000), "5h");
  assertEquals(formatTrashRemaining(29 * DAY_MS + 5), "29d");
});

test("trashed standalone and session drafts carry timestamps, origin labels, and retention deadlines", () => {
  const drafts = [
    draft("doc-1", "live", true, { trashed_at_ms: 4_000 }),
    draft("sess-draft", null, true, { trashed_at_ms: 5_000, source_session_id: "sess-a" }),
  ];
  const titles = new Map([["sess-a", "Matrix UX"]]);
  const tree = buildTrashTree([], { folders: [folder("live", null)], placement: {} }, drafts, new Set(), 30, titles);
  assertEquals(tree.rows.map((row) => row.key), [
    trashRowKey("draft", "sess-draft"),
    trashRowKey("draft", "doc-1"),
  ]);
  assertEquals(tree.rows[0]?.trashedAt, 5_000);
  assertEquals(tree.rows[0]?.origin, "Matrix UX");
  assertEquals(tree.rows[1]?.trashedAt, 4_000);
  assertEquals(tree.rows[1]?.origin, "Global › LIVE");
  assertEquals(tree.soonest, 4_000 + 30 * DAY_MS);
});

test("pinned live workers count as working even when background_tasks is zero", () => {
  const idle = session("idle", { status: "running", background_tasks: 0 });
  const pinned = session("pinned", { status: "running", background_tasks: 0, worker_pinned: true });
  assertEquals(sessionIsWorking(idle), false);
  assertEquals(sessionIsWorking(pinned), true);

  const tree: SessionFoldersValue = {
    folders: [folder("f", null)],
    placement: { idle: "f", pinned: "f" },
  };
  const plan = folderDeletePlan("f", [idle, pinned], tree, []);
  assertEquals(plan.sessions.map((entry) => [entry.session.id, entry.working]), [
    ["idle", false],
    ["pinned", true],
  ]);
});

test("pinned Trash refusal detection and permanent-delete fallback shape", () => {
  assertEquals(
    isPinnedTrashRefusal(
      new Error("This session has background work or its worker has not reported task state."),
    ),
    true,
  );
  assertEquals(isPinnedTrashRefusal(new Error("has background work running; stop it first")), true);
  assertEquals(isPinnedTrashRefusal(new Error("viewers cannot delete sessions")), false);
  assertEquals(isPinnedTrashRefusal("not an error"), false);

  const fallback = sessionForPermanentDeleteFallback(session("busy-pinned", { status: "busy" }));
  assertEquals(fallback.status, "running");
  assertEquals(fallback.worker_pinned, true);
  assertEquals(sessionIsWorking(fallback), true);
});

test("passive-only daemon sessions still require background-work Trash protection", () => {
  assertEquals(sessionIsWorking(session("daemon", {
    status: "running", background_tasks: 1, passive_background_tasks: 1,
  })), true);
});

test("the new Matrix never deletes, and moves only the session itself", () => {
  const child = { parent_session_id: "n-a", parent_relation: "spawned" as const };
  const tree = buildTrashTree(
    [session("n-b", { trashed_at_ms: 2_000, ...child }), session("loose", { trashed_at_ms: 3_000 })],
    { folders: [], placement: {} }, [], new Set(), 30,
  );
  // A child moved alone can be found and restored.
  assertEquals(tree.rows.map((row) => row.key), ["trash:session:loose", "trash:session:n-b"]);
  assertEquals(tree.soonest, 3_000 + 30 * DAY_MS);
  assertEquals(emptiableTrash(tree, value).sessions.map((item) => item.id), ["loose"]);
  // Background work of the old kind would offer to delete for good instead.
  assertEquals(sessionIsWorking(session("n-a", { background_tasks: 1 })), false);
  assertEquals(sessionIsWorking(session("n-a", { status: "busy" })), true);
  assertEquals(sidebarDescendantCount("n-a", [session("n-a"), session("n-b", child)], value), 0);
});
