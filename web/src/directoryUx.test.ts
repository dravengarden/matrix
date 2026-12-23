import { SessionActionCancelled } from "./sessionActionWait";
import { test } from "bun:test";
import { assertEquals } from "../../tools/test-assert.ts";
import { directoryProjectRows, directoryProjects, findDirectoryProject } from "./directoryProjects";
import { deleteSelectedSessions, directorySessions } from "./directorySessions";
import type { MachineSummary, SessionMeta } from "./protocol";
import type { SessionFoldersValue } from "./sessionFolders";

test("project ancestry follows registered paths, not slash labels or path-prefix collisions", () => {
  const machine = {
    id: "hawk",
    display_name: "Hawk",
    local: true,
    connected: true,
    workspaces: [
      {
        id: "root",
        display_name: "columbus",
        canonical_path: "/work/columbus",
      },
      {
        id: "child",
        display_name: "columbus/argus",
        canonical_path: "/work/columbus/projects/argus",
      },
      {
        id: "fake",
        display_name: "columbus/unrelated",
        canonical_path: "/elsewhere",
      },
      {
        id: "prefix",
        display_name: "sibling",
        canonical_path: "/work/columbus-other",
      },
    ],
  } as MachineSummary;
  const projects = directoryProjects([machine]);
  assertEquals(projects.find((p) => p.value === "child")?.parent, "root");
  assertEquals(projects.find((p) => p.value === "fake")?.parent, null);
  assertEquals(projects.find((p) => p.value === "prefix")?.parent, null);
  assertEquals(
    directoryProjectRows(projects, new Set(), "").some((row) =>
      row.project.value === "child"
    ),
    false,
  );
  assertEquals(
    directoryProjectRows(projects, new Set(["root"]), "").find((row) =>
      row.project.value === "child"
    )?.depth,
    1,
  );
  assertEquals(
    directoryProjectRows(projects, new Set(), "argus").map((row) =>
      row.project.value
    ),
    ["child"],
  );
  assertEquals(directoryProjects([machine], "missing"), []);
});

test("hidden rows remain searchable and selected, and visible descendants stay reachable", () => {
  const machine = {
    id: "hawk",
    display_name: "Hawk",
    local: true,
    connected: true,
    picker_hidden_workspaces: ["parent", "leaf", "unknown"],
    workspaces: [
      { id: "root", display_name: "Root", canonical_path: "/work" },
      { id: "parent", display_name: "Root/Hidden parent", canonical_path: "/work/parent" },
      {
        id: "child",
        display_name: "Root/Hidden parent/Child",
        canonical_path: "/work/parent/child",
      },
      {
        id: "leaf",
        display_name: "Root/Hidden parent/Child/Integration",
        canonical_path: "/work/parent/child/leaf",
      },
    ],
  } as MachineSummary;
  const projects = directoryProjects([machine]);
  const rowShape = (rows: ReturnType<typeof directoryProjectRows>) =>
    rows.map(({ project, depth, branch }) => [project.value, depth, branch]);
  const expanded = new Set(["root", "parent", "child"]);
  assertEquals(projects.length, 4);
  assertEquals(projects.find((p) => p.value === "child")?.parent, "parent");
  assertEquals(rowShape(directoryProjectRows(projects, expanded, "")), [
    ["root", 0, true],
    ["child", 1, false],
  ]);
  const search = directoryProjectRows(projects, expanded, "integration");
  assertEquals(rowShape(search), [["leaf", 0, false]]);
  assertEquals(search[0]?.project.hidden, true);
  const selected = directoryProjectRows(projects, new Set(), "", "leaf");
  assertEquals(rowShape(selected), [
    ["leaf", 0, false],
    ["root", 0, true],
  ]);
  assertEquals(rowShape(directoryProjectRows(projects, expanded, "", undefined, true)), [
    ["root", 0, true],
    ["parent", 1, true],
    ["child", 2, true],
    ["leaf", 3, false],
  ]);
});

test("legacy folder defaults resolve IDs and exact raw names containing the detail separator", () => {
  const machine = {
    id: "hawk",
    display_name: "Hawk",
    local: true,
    connected: true,
    picker_hidden_workspaces: ["private"],
    workspaces: [
      { id: "home", display_name: "Top", canonical_path: "/work" },
      { id: "private", display_name: "Client · Private", canonical_path: "/work/private" },
      { id: "other", display_name: "private", canonical_path: "/other" },
    ],
  } as MachineSummary;
  const projects = directoryProjects([machine]);
  assertEquals(findDirectoryProject(projects, "Client"), undefined);
  assertEquals(findDirectoryProject(projects, "Client · Private")?.value, "private");
  assertEquals(findDirectoryProject(projects, "private")?.value, "private");
  assertEquals(findDirectoryProject(projects, "Client · Private")?.hidden, true);
});

test("batch selection respects explicit Global placement, project filing and subtree boundaries", () => {
  const tree: SessionFoldersValue = {
    folders: [
      { id: "root", name: "Root", parent: null, position: 0, project: "acme" },
      {
        id: "child",
        name: "Child",
        parent: "root",
        position: 0,
        project: null,
      },
      { id: "other", name: "Other", parent: null, position: 1, project: null },
    ],
    placement: { nested: "child", outside: "other", global: "" },
  };
  const sessions = ["auto", "nested", "outside", "global"].map((
    id,
  ): SessionMeta => ({
    id,
    title: id,
    provider: "codex",
    cwd: "/work",
    workspace_name: "acme",
    status: "running",
  }));
  sessions.push({
    ...sessions[0]!,
    id: "managed",
    execution_binding: {
      schema: 1,
      phase: "managed_child",
      parent_session_id: "auto",
    },
  });
  assertEquals(
    directorySessions(sessions, tree, "root", false).map((s) => s.id),
    ["auto"],
  );
  assertEquals(
    directorySessions(sessions, tree, "root", true).map((s) => s.id),
    ["auto", "nested"],
  );
});

test("batch deletion bounds requests, deduplicates identities, and preserves individual failures", async () => {
  let active = 0;
  let peak = 0;
  const calls: string[] = [];
  const failures = await deleteSelectedSessions(
    ["a", "b", "c", "d", "e", "a"],
    async (id) => {
      active++;
      peak = Math.max(peak, active);
      calls.push(id);
      await Promise.resolve();
      active--;
      if (id === "b") throw new Error("Machine offline");
    },
  );
  assertEquals(peak, 4);
  assertEquals(calls.sort(), ["a", "b", "c", "d", "e"]);
  assertEquals(failures, { b: "Machine offline" });
});


test("serialized confirmed session requests stop at the first unsent cancellation", async () => {
  const calls: string[] = [];
  const failures = await deleteSelectedSessions(["a", "b", "c"], async (id) => {
    calls.push(id);
    if (id === "b") throw new SessionActionCancelled();
  }, 1);
  assertEquals(calls, ["a", "b"]);
  assertEquals(failures, {});
});
