import { test } from "bun:test";
import { strict as assert } from "node:assert";
import type { Sortable } from "../useSortable";
import { buildSessionTree, sessionTreeRowKey, type FolderRow } from "../sessionTree";
import type { SessionMeta } from "../protocol";
import type React from "react";
import {
  folderRowDependencies,
  renderSessionTreeRow,
  sessionDragDependencies,
  sessionRowDependencies,
  type SessionListRowsContext,
} from "./SessionListRows";
import { buildSessionListRowStyles, sameRowDependencies } from "./sessionListRowStyles";

function sortable(draggingId: string | null, shifted: string[] = []): Sortable {
  return {
    draggingId,
    drag: draggingId
      ? { id: draggingId, originIndex: 0, targetIndex: shifted.length, depthSteps: 0 }
      : null,
    itemStyle: (id) =>
      draggingId
        ? { transform: shifted.includes(id) ? "translateY(-32px)" : "translateY(0px)" }
        : {},
  } as Sortable;
}

test("[PERF-CI-02] [PERF-CI-03] unrelated sessions, callbacks and Order mode do not invalidate folder chrome", () => {
  const row: FolderRow = {
    kind: "folder",
    folder: { id: "f", name: "Folder", project: null, parent: null, position: 0 },
    depth: 0,
    expanded: true,
    sessionCount: 1,
    status: null,
    activity: { working: 0, live: 1, attention: 0 },
  };
  const ctx = {
    desktop: true,
    styles: buildSessionListRowStyles(true, false),
    sortable: sortable(null),
    moveLabelOf: () => undefined,
    dropHighlight: () => null,
    sessions: [],
    pinned: false,
    onPick: () => {},
  } as unknown as SessionListRowsContext;
  const first = folderRowDependencies(row, "folder:f", ctx);
  assert(
    sameRowDependencies(
      first,
      folderRowDependencies({ ...row, activity: { ...row.activity } }, "folder:f", {
        ...ctx,
        sessions: [...ctx.sessions],
        onPick: () => {},
        pinned: true,
        sortable: sortable("other"),
      }),
    ),
  );
  assert(
    !sameRowDependencies(
      first,
      folderRowDependencies({ ...row, sessionCount: 2 }, "folder:f", ctx),
    ),
  );
});

test("[PERF-CI-02] only the lifted row and changed gap offsets invalidate Desktop session drag deps", () => {
  const base = { desktop: true, sortable: sortable(null), dropFolderName: null };
  const drag = { ...base, sortable: sortable("lifted", ["crossed"]), dropFolderName: "Folder" };
  const further = { ...drag, sortable: sortable("lifted", ["crossed", "next"]) };
  for (const id of ["resting", "another"]) {
    assert(
      sameRowDependencies(sessionDragDependencies(base, id), sessionDragDependencies(drag, id)),
    );
    assert(
      sameRowDependencies(sessionDragDependencies(drag, id), sessionDragDependencies(further, id)),
    );
  }
  assert(
    !sameRowDependencies(
      sessionDragDependencies(base, "lifted"),
      sessionDragDependencies(drag, "lifted"),
    ),
  );
  assert(
    !sameRowDependencies(
      sessionDragDependencies(drag, "next"),
      sessionDragDependencies(further, "next"),
    ),
  );
  assert(
    sameRowDependencies(
      sessionDragDependencies(drag, "crossed"),
      sessionDragDependencies(further, "crossed"),
    ),
  );
});

test("[PERF-CI-01] [PERF-CI-02] ordinary switches and Order mode only invalidate the two selected rows in a 524-row list", () => {
  const ctx = {
    desktop: true,
    activeId: "s0",
    pinned: false,
    sortable: sortable(null),
    handedOff: new Set(),
    dropHighlight: () => null,
  } as unknown as SessionListRowsContext;
  const facts = {
    deleting: false,
    jumpLabel: undefined,
    pulse: undefined,
    childSummary: undefined,
    childrenExpanded: false,
    childAttentionSig: "",
  };
  const rows = Array.from({ length: 524 }, (_, index) => ({
    kind: "session" as const,
    depth: 0,
    folder: null,
    session: {
      id: `s${index}`,
      title: `Session ${index}`,
      provider: "codex",
      cwd: "/",
      status: "running" as const,
    },
  }));
  const switched = { ...ctx, activeId: "s523", pinned: true };
  const changed = rows.filter(
    (row) =>
      !sameRowDependencies(
        sessionRowDependencies(row, ctx, facts),
        sessionRowDependencies(row, switched, facts),
      ),
  );
  assert.deepEqual(
    changed.map((row) => row.session.id),
    ["s0", "s523"],
  );
});

// Exercise the memo component returned by the production row mapper, not a
// separate simulation of which SessionMeta fields might matter. This is a
// deterministic count of wrapper render eligibility (no browser or timing).
test("[ci-count] 1000 Desktop rows: one status update invalidates one wrapper and its folder; metadata ticks invalidate none", () => {
  const sessions: SessionMeta[] = Array.from({ length: 1000 }, (_, index) => ({
    id: `s${index}`,
    title: `Session ${index}`,
    provider: "codex",
    cwd: "/",
    status: "running",
  }));
  const folders = {
    folders: ["a", "b", "c"].map((id, position) => ({
      id,
      position,
      name: id,
      parent: null,
      project: null,
    })),
    placement: Object.fromEntries(sessions.map((s, index) => [s.id, ["a", "b", "c"][index % 3]!])),
  };
  const base = {
    desktop: true,
    styles: buildSessionListRowStyles(true, false),
    sortable: sortable(null),
    moveLabelOf: () => undefined,
    dropHighlight: () => null,
    handedOff: new Set(),
    deletingSessionIds: new Set(),
    expandedParentIds: new Set(),
    fold: { pulseSx: () => undefined },
    activeId: "s0",
    pinned: false,
    sessionFolders: folders,
  } as unknown as SessionListRowsContext;
  const live = { current: base };
  function wrappers(next: SessionMeta[]) {
    const tree = buildSessionTree(next, folders, new Set());
    const ctx = {
      ...base,
      sessions: next,
      childrenByParent: tree.childrenByParent,
      childSummaries: tree.childSummaries,
      onPick: () => {},
    };
    live.current = ctx;
    return new Map(
      tree.rows.map((row) => {
        const key = sessionTreeRowKey(row);
        const mapped = renderSessionTreeRow(row, key, ctx, {
          live,
          attention: { sessions: next, folders, onPick: ctx.onPick },
        })!;
        const wrapper =
          row.kind === "folder"
            ? (mapped.props as { children: React.ReactElement }).children
            : mapped;
        return [key, wrapper] as const;
      }),
    );
  }
  function changed(before: ReturnType<typeof wrappers>, after: ReturnType<typeof wrappers>) {
    return [...after]
      .flatMap(([key, next]) => {
        const previous = before.get(key)!;
        assert.equal(previous.type, next.type);
        const memo = next.type as unknown as {
          compare: (previous: unknown, next: unknown) => boolean;
        };
        assert.equal(typeof memo.compare, "function", `${key} must have a wrapper memo boundary`);
        return memo.compare(previous.props, next.props) ? [] : [key];
      })
      .sort();
  }
  const before = wrappers(sessions);
  assert.equal(before.size, 1003);
  const status = sessions.map((s) => (s.id === "s7" ? { ...s, status: "busy" as const } : s));
  const after = wrappers(status);
  // Ordinary Desktop status transitions (running <-> busy <-> starting <-> exited)
  // update only the row's live DesktopRowStatusGlyph leaf; the heavy session row
  // shell stays memoized while the owning folder updates its working-count badge.
  assert.deepEqual(changed(before, after), ["folder:b"]);
  const metadata = status.map((s) => ({
    ...s,
    updated_at_ms: 42,
    context_used: 123,
    context_size: 1000,
  }));
  assert.deepEqual(changed(after, wrappers(metadata)), []);
  // Badge-bearing status transitions (crashed / interrupted) still invalidate the row shell.
  const crashed = status.map((s) => (s.id === "s7" ? { ...s, status: "crashed" as const } : s));
  assert.deepEqual(changed(after, wrappers(crashed)), ["folder:b", "s7"]);
  // Four-session JANK status churn across 20 pushes invalidates 0 session row shells.
  let current = before;
  let sessionShellInvalidations = 0;
  for (let push = 0; push < 20; push++) {
    const nextStatus = push % 2 === 0 ? ("busy" as const) : ("running" as const);
    const nextSessions = sessions.map((s) =>
      s.id === "s7" || s.id === "s14" || s.id === "s21" || s.id === "s28"
        ? { ...s, status: nextStatus }
        : s,
    );
    const nextWrappers = wrappers(nextSessions);
    sessionShellInvalidations += changed(current, nextWrappers).filter(
      (key) => !key.startsWith("folder:"),
    ).length;
    current = nextWrappers;
  }
  assert.equal(sessionShellInvalidations, 0);
});

test("root_browsers_follow_sessions_in_one_section", () => {
  const browser = {
    origin: "general" as const,
    id: "brw-abc123",
    browser_id: "brw-abc123",
    folder_id: null,
    label: "Research",
    running: false,
    state: null,
    deleting: false,
    pinned: false,
    pinned_machine: null,
    machines: [{ machine_id: "ovh", guarded: false }],
    accounts: [],
  };
  const tree = buildSessionTree(
    [{ id: "s", title: "Session", cwd: "/", status: "running" } as SessionMeta],
    { folders: [], placement: {} },
    new Set(),
    [],
    ["browser:brw-abc123", "session:s"],
    undefined,
    [],
    [browser],
    true,
  );
  assert.deepEqual(tree.rows.map(sessionTreeRowKey), ["s", "section:browsers"]);
  const section = tree.rows[1];
  assert(section?.kind === "browser" && "browsers" in section);
  assert.deepEqual(section.browsers, [browser]);
  assert(section.creatable);
});
