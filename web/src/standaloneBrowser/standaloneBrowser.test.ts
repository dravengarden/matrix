import { test } from "bun:test";
import { assert, assertEquals } from "../../../tools/test-assert.ts";
import { validBrowserState } from "../machineBrowser/api";
import { buildSessionTree, sessionTreeRowKey } from "../sessionTree";
import { EMPTY_SESSION_FOLDERS } from "../sessionFolders";
import { normalizeStartUrl } from "./api";
import { browserHashId, browserIdOf, browserKey } from "./route";
import { sidebarBrowsers } from "./sidebar";

test("start pages are https pages the Machine and the launcher both accept", () => {
  assertEquals(normalizeStartUrl("example.com"), "https://example.com");
  assertEquals(normalizeStartUrl(" https://example.com/a?b=1 "), "https://example.com/a?b=1");
  assertEquals(normalizeStartUrl("http://example.com"), null);
  assertEquals(normalizeStartUrl("https://"), null);
  assertEquals(normalizeStartUrl("https://user@example.com"), null);
  assertEquals(normalizeStartUrl('https://example.com/"x'), null);
  assertEquals(normalizeStartUrl(""), null);
});

test("browser workspace keys and routes name only brw- ids", () => {
  assertEquals(browserIdOf(browserKey("brw-abc123")), "brw-abc123");
  assertEquals(browserIdOf("browser:sess-1"), null);
  assertEquals(browserIdOf("pinned_doc:x"), null);
  assertEquals(browserHashId("#browser/brw-abc123"), "brw-abc123");
  assertEquals(browserHashId("#browser/../x"), null);
});

test("a standalone state names its instance by browser id for the viewer", () => {
  const state = {
    instance: { browser_id: "brw-abc123", instance_id: "b-1", incarnation: 2 },
    state: "detached",
    observed_at_ms: 1,
  };
  assert(validBrowserState(state));
  assertEquals((state.instance as { account_id?: string }).account_id, "brw-abc123");
});

test("browser rows join the Sessions tree in their folder", () => {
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
