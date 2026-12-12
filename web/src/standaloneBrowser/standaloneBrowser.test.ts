import { test } from "bun:test";
import { assert, assertEquals } from "../../../tools/test-assert.ts";
import { validBrowserState } from "../machineBrowser/api";
import { buildSessionTree, sessionTreeRowKey } from "../sessionTree";
import { EMPTY_SESSION_FOLDERS } from "../sessionFolders";
import { resumeHiddenStandalone } from "./resumeHidden";
import { normalizeStartUrl } from "./api";
import { browserHashId, browserIdOf, browserKey } from "./route";
import { sidebarBrowsers } from "./sidebar";

test("start_pages_are_https_pages_the_machine_and_the_launcher_accept", () => {
  assertEquals(normalizeStartUrl("example.com"), "https://example.com");
  assertEquals(normalizeStartUrl(" https://example.com/a?b=1 "), "https://example.com/a?b=1");
  assertEquals(normalizeStartUrl("http://example.com"), null);
  assertEquals(normalizeStartUrl("https://"), null);
  assertEquals(normalizeStartUrl("https://user@example.com"), null);
  assertEquals(normalizeStartUrl('https://example.com/"x'), null);
  assertEquals(normalizeStartUrl(""), null);
});

test("browser_workspace_keys_and_routes_name_only_brw_ids", () => {
  assertEquals(browserIdOf(browserKey("brw-abc123")), "brw-abc123");
  assertEquals(browserIdOf("browser:sess-1"), null);
  assertEquals(browserIdOf("pinned_doc:x"), null);
  assertEquals(browserHashId("#browser/brw-abc123"), "brw-abc123");
  assertEquals(browserHashId("#browser/../x"), null);
});

test("a_standalone_state_names_its_instance_by_browser_id", () => {
  const state = {
    instance: { browser_id: "brw-abc123", instance_id: "b-1", incarnation: 2 },
    state: "detached",
    observed_at_ms: 1,
  };
  assert(validBrowserState(state));
  assertEquals((state.instance as { account_id?: string }).account_id, "brw-abc123");
});

test("browser_rows_join_the_sessions_tree_in_their_folder", () => {
  const browsers = sidebarBrowsers({
    status: "ready",
    list: {
      gate: "enabled",
      limit: 8,
      capable_machines: [{ machine_id: "ovh" }],
      browsers: [
        {
          browser_id: "brw-abc123",
          revision: 1,
          label: "Docs",
          machine_id: "ovh",
          folder_id: "missing-folder",
          position: 1,
          start_url: null,
          start_navigated: false,
          deleting: false,
          pending_reset: false,
          profile_revision: 0,
          created_ms: 1,
          state: null,
        },
      ],
    },
  });
  const tree = buildSessionTree(
    [],
    EMPTY_SESSION_FOLDERS,
    new Set(),
    [],
    [],
    undefined,
    [],
    browsers,
  );
  assertEquals(tree.rows.map(sessionTreeRowKey), ["browser:brw-abc123"]);
  // A folder that no longer exists files the browser at the top level.
  assertEquals(tree.folderOf.get("browser:brw-abc123"), null);
});

test("mobile_browser_rows_follow_folder_expansion_and_keep_the_standalone_key", () => {
  const folder = { id: "f", name: "Work", parent: null, position: 0, project: null };
  const browser = {
    browser_id: "brw-abc123",
    label: "Research",
    machine_id: "ovh",
    folder_id: folder.id,
    deleting: false,
    running: true,
  };
  const rows = (collapsed: string[]) =>
    buildSessionTree(
      [],
      { folders: [folder], placement: {} },
      new Set(collapsed),
      [],
      [],
      undefined,
      [],
      [browser],
    ).rows;
  assertEquals(rows(["f"]).map(sessionTreeRowKey), ["folder:f"]);
  const expanded = rows([]);
  assertEquals(expanded.map(sessionTreeRowKey), ["folder:f", "browser:brw-abc123"]);
  assertEquals(expanded[1]?.depth, 1);
  const row = expanded[1];
  assert(row?.kind === "browser");
  assertEquals(browserIdOf(sessionTreeRowKey(row)), browser.browser_id);
});

test("returning to a standalone tab only reopens eligible hibernations", () => {
  const event = { instance: { account_id: "brw-a", instance_id: "a", incarnation: 1 }, observed_at_ms: 1 };
  assertEquals(resumeHiddenStandalone(null), "stop");
  assertEquals(resumeHiddenStandalone({ ...event, state: "detached" }), "attach");
  assertEquals(resumeHiddenStandalone({ ...event, state: "attached" }), "stop");
  assertEquals(resumeHiddenStandalone({ ...event, state: "hibernated", reason: "grace" }), "open");
  for (const reason of ["deadline", "owner_request", "reclaim", "failed"]) {
    assertEquals(resumeHiddenStandalone({ ...event, state: "hibernated", reason }), "stop");
  }
});
