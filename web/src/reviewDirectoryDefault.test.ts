import { test } from "bun:test";
import { assert, assertEquals } from "../../tools/test-assert.ts";
import {
  inheritedReviewDirectory,
  resolveReviewDirectory,
  reviewCodeContext,
  worktreeContextId,
} from "./reviewDirectoryDefault";
import { validReviewDirectory } from "./reviewDirectoryIdentity";
import {
  EMPTY_SESSION_FOLDERS,
  sessionFolderMutators as m,
} from "./sessionFolders";
import type { MachineSummary, SessionMeta } from "./protocol";

const session: SessionMeta = {
  id: "task",
  title: "Task",
  provider: "codex",
  status: "exited",
  machine_id: "ovh",
  cwd: "/runtime/task",
  workspace_id: "cowboy",
  workspace_name: "Matrix",
  workspace_source_path: "/projects/cowboy",
  execution_binding: {
    schema: 1,
    runtime: { machine_id: "ovh", cwd: "/runtime/task" },
    environment: { machine_id: "hawk", protocol: 1 },
    workspace: { cwd: "/tasks/feature" },
  },
};
const machines: MachineSummary[] = [{
  id: "hawk",
  display_name: "Hawk",
  platform: "linux",
  architecture: "x86_64",
  status: "online",
  connected: true,
  local: true,
  schedulable: true,
  capacity: { max_sessions: 20, draining: false },
  active_sessions: 0,
  components: [],
  plugins: [],
  workspaces: [{
    id: "cowboy",
    display_name: "Matrix",
    canonical_path: "/projects/cowboy",
  }],
}];

test("Review defaults inherit live, distinguish Automatic, and follow directory moves", () => {
  let tree = m.create(EMPTY_SESSION_FOLDERS, {
    id: "root",
    name: "Root",
    parent: null,
    project: "Matrix",
    defaults: { review_directory: "project" },
  });
  tree = m.create(tree, { id: "child", name: "Child", parent: "root" });
  tree = { ...tree, placement: { task: "child" } };
  const inherited = inheritedReviewDirectory(session, tree, undefined);
  assertEquals(inherited.value, "project");
  assertEquals(inherited.sourceId, "root");
  assertEquals(inheritedReviewDirectory(session, tree, null).value, null);
  assertEquals(
    inheritedReviewDirectory(session, tree, "workspace::hawk::cowboy").source,
    "This session",
  );
  tree = m.defaults(tree, { id: "child", values: { review_directory: null } });
  assertEquals(inheritedReviewDirectory(session, tree, undefined).value, null);
  tree = m.defaults(tree, {
    id: "child",
    values: {},
    inherit: ["review_directory"],
  });
  assertEquals(
    inheritedReviewDirectory(session, tree, undefined).value,
    "project",
  );
  tree = m.move(tree, { id: "child", parent: null });
  assertEquals(
    inheritedReviewDirectory(session, tree, undefined).value,
    undefined,
  );
  assertEquals(
    inheritedReviewDirectory(session, tree, "project").value,
    "project",
  );
});

test("Zed directory identities never mistake labels or paths for registered scopes", () => {
  for (const value of ["project", "workspace::hawk::cowboy", "session::task"]) {
    assert(validReviewDirectory(value));
  }
  for (
    const value of [
      "/tmp",
      "Matrix",
      "workspace::hawk::",
      "session::",
      "session::a::b",
      "session::a\n",
      "session::" + "中".repeat(340),
    ]
  ) assertEquals(validReviewDirectory(value), false);
});

test("automatic Zed browsing uses real files Machine, with explicit project and worktree overrides", () => {
  assertEquals(
    resolveReviewDirectory(undefined, session, [session], machines).context
      ?.cwd,
    "/tasks/feature",
  );
  assertEquals(
    resolveReviewDirectory(null, session, [session], machines).context
      ?.machineId,
    "hawk",
  );
  assertEquals(
    resolveReviewDirectory("project", session, [session], machines).context
      ?.sessionId,
    "workspace::hawk::cowboy",
  );
  assertEquals(
    resolveReviewDirectory("session::task", session, [session], machines)
      .context?.cwd,
    "/tasks/feature",
  );
  assert(
    resolveReviewDirectory("session::gone", session, [session], machines).error,
  );
  assert(
    resolveReviewDirectory(
      "workspace::ovh::cowboy",
      session,
      [session],
      machines,
    ).error,
  );
  const preparing = {
    ...session,
    execution_binding: {
      schema: 1,
      phase: "preparing",
      machine_id: "hawk",
      runtime: { machine_id: "ovh", cwd: "/runtime/task" },
    },
  };
  assertEquals(
    resolveReviewDirectory(undefined, preparing, [preparing], machines).context,
    undefined,
  );
  const fallback = { ...session, machine_id: "hawk", cwd: "" };
  delete fallback.execution_binding;
  assertEquals(
    resolveReviewDirectory(null, fallback, [fallback], machines).context?.cwd,
    "/projects/cowboy",
  );
});

test("a worktree context round-trips its path and needs its project", () => {
  const id = worktreeContextId("hawk", "suger", "/tasks/é/feature");
  const machine = {
    id: "hawk",
    display_name: "Hawk",
    local: true,
    workspaces: [{ id: "suger", display_name: "Suger", canonical_path: "/p" }],
  } as unknown as MachineSummary;
  const owner = { id: "s", cwd: "/x", title: "s", provider: "codex", status: "exited" } as SessionMeta;
  const { context } = resolveReviewDirectory(id, owner, [owner], [machine]);
  assertEquals(context?.cwd, "/tasks/é/feature");
  assertEquals(context?.title, "Suger · feature");
  assertEquals(context?.kind, "Worktree");
  assertEquals(context?.sessionId, id);
  assertEquals(resolveReviewDirectory(id, owner, [owner], []).context, undefined);
  const remote = { ...machine, local: false } as MachineSummary;
  assertEquals(resolveReviewDirectory(id, owner, [owner], [remote]).context, undefined);
});

test("a session's own worktree is its bound workspace, never a project override", () => {
  const bound = { sessionId: "task", cwd: "/tasks/feature" };
  const read = (value: string | null | undefined, over: Partial<Parameters<typeof reviewCodeContext>[0]> = {}) =>
    reviewCodeContext({
      explicit: undefined,
      resolved: resolveReviewDirectory(value, session, [session], machines),
      ownerSessionId: "task",
      bound,
      executionUsable: true,
      ...over,
    });
  // Remote PRs and linked sessions are offered only without a project context.
  for (const value of [undefined, null, "session::task"]) {
    assertEquals(read(value).project, undefined);
    assertEquals(read(value).workspace, bound);
  }
  const project = read("project");
  const inherited = resolveReviewDirectory("project", session, [session], machines);
  assert(inherited.context);
  assertEquals(project.project?.sessionId, inherited.context?.sessionId);
  assertEquals(project.workspace, project.project);
  const explicit = { sessionId: "session::other", cwd: "/tasks/other" };
  assertEquals(read(undefined, { explicit }).project, explicit);
  assertEquals(read(undefined, { explicit }).workspace, explicit);
});

test("Review without a readable directory waits instead of opening an empty workspace", () => {
  const read = (cwd: string, executionUsable: boolean, error?: string) =>
    reviewCodeContext({
      explicit: undefined,
      resolved: error ? { error } : {},
      ownerSessionId: "task",
      bound: { sessionId: "task", cwd },
      executionUsable,
    }).workspace?.sessionId ?? null;
  assertEquals(read("", true), null);
  assertEquals(read("", false), "task");
  assertEquals(read("/tasks/feature", true), "task");
  assertEquals(read("/tasks/feature", true, "Loading directory defaults…"), null);
});

test("Review takes its code context from the tested rule", async () => {
  const hook = await Bun.file(new URL("./mobile/review/useReviewWorkspaceBinding.ts", import.meta.url)).text();
  assert(hook.includes("const { project: projectCodeContext, workspace } = reviewCodeContext({"));
});
