import { test } from "bun:test";
import { assert, assertEquals } from "../../../tools/test-assert.ts";
import type { BrowserIndexRow, StandaloneBrowserList } from "./api";
import { browserKey, browserHashId, cardRoute, cardMatches, parseBrowserRoute } from "./route";
import { browserReads } from "./store";
import { browserTabExists } from "./tabs";
import { browserGroups, sidebarBrowsers } from "./sidebar";
import { indexDestination, panelDestination } from "./destination";

const share = "11111111-1111-4111-8111-111111111111";
const fox = "22222222-2222-4222-8222-222222222222";
const lynx = "33333333-3333-4333-8333-333333333333";
const member = (id: string) => ({ id, label: id, provider: "codex", browser_enabled: true });
const shared: BrowserIndexRow = {
  origin: "shared",
  id: share,
  label: "Team",
  revision: 5,
  accounts: [member(lynx), member(fox)],
  machines: [],
  state: null,
  pinned: false,
  pinned_machine: null,
  deleting: false,
};
const list = (...ids: string[]): StandaloneBrowserList => ({
  gate: "enabled",
  limit: 8,
  capable_machines: [],
  browsers: ids.map((browser_id) => ({
    browser_id,
    revision: 1,
    label: "Current " + browser_id,
    machine_id: "alpha",
    folder_id: "folder",
    position: 0,
    start_url: null,
    start_navigated: false,
    deleting: false,
    pending_reset: false,
    profile_revision: 1,
    created_ms: 1,
    state: null,
  })),
});

test("card navigation binds the originating member and revision while keeping the share tab key", () => {
  const route = cardRoute(fox, { share_id: share, revision: 5 });
  const request = parseBrowserRoute(route);
  assert(request?.card);
  assertEquals(browserHashId("#browser/" + route), "shared/" + share);
  assertEquals(request.card, { account: fox, revision: 5 });
  assert(cardMatches(shared, request.card));
  assert(!cardMatches({ ...shared, accounts: [member(lynx)] }, request.card));
  assert(!cardMatches({ ...shared, revision: 6 }, request.card));
  assertEquals(parseBrowserRoute(route.replace("&revision=5", "")), null);
  assertEquals(parseBrowserRoute("shared/" + share)?.card, undefined);
  assertEquals(cardRoute(fox), "account/" + fox);
});

test("failed index refresh keeps shared rows but takes general membership, state and labels from the list", () => {
  const old = "brw-abc123",
    kept = "brw-abc124",
    created = "brw-abc125";
  const previous = browserReads(
    list(old, kept),
    [
      shared,
      ...[old, kept].map((id) => ({
        ...shared,
        origin: "general" as const,
        id,
        accounts: [],
        machines: [{ machine_id: "alpha", guarded: true }],
      })),
    ],
    { status: "unknown" },
  );
  const fresh = list(kept, created);
  const next = browserReads(
    { ...fresh, browsers: fresh.browsers.map((row) => ({ ...row, label: "New", deleting: true })) },
    undefined,
    previous,
  );
  const rows = sidebarBrowsers(next);
  assertEquals(
    rows.map((row) => row.browser_id),
    ["shared/" + share, kept, created],
  );
  assertEquals(rows[1]?.label, "New");
  assert(rows[1]?.deleting);
  assert(rows[1]?.machines[0]?.guarded);
  assertEquals(rows[2]?.machines[0]?.machine_id, "alpha");
  assertEquals(sidebarBrowsers(browserReads(list(), [], next)), []);
});

test("a failed first index read cannot prune saved account or share tabs", () => {
  const failed = browserReads(list(), undefined, { status: "unknown" });
  const success = browserReads(list(), [], failed);
  const titles = new Map<string, string>();
  for (const id of ["account/" + fox, "shared/" + share]) {
    assertEquals(browserTabExists(browserKey(id), failed, titles), true);
    assertEquals(browserTabExists(browserKey(id), success, titles), false);
  }
  assertEquals(browserTabExists(browserKey("brw-abc123"), failed, titles), false);
  assertEquals(browserTabExists("other", failed, titles), undefined);
});

test("pin and destination guard compose before placement and across multiple allowed Machines", () => {
  const pin = { ...shared, pinned: true, pinned_machine: "alpha", pinned_guarded: true };
  const read = {
    machine_id: null,
    state: null,
    admission: null,
    placements: [],
    pinned: true,
    pinned_machine: "alpha",
    guarded_machines: ["alpha"],
  };
  const guarded = "ALPHA only · Claude and Anthropic sites are blocked here.";
  assertEquals(indexDestination(pin), guarded);
  assertEquals(panelDestination(read, []), guarded);
  const machines = [
    { machine_id: "alpha", guarded: true },
    { machine_id: "beta", guarded: false },
  ];
  assertEquals(indexDestination({ ...pin, pinned_guarded: false, machines }), guarded);
  const both = indexDestination({ ...pin, pinned_machine: null, machines });
  assert(both.includes("ALPHA") && both.includes("BETA") && both.includes("blocked"));
  const multiple = { ...read, pinned_machine: null, capable_machines: machines };
  assert(panelDestination(multiple, []).includes("BETA"));
  const running = panelDestination({ ...multiple, machine_id: "alpha" }, [
    { id: "alpha", display_name: "First" },
  ]);
  assert(running.includes("First") && running.includes("blocked"));
});

test("sidebar placement keeps running, placed and shared browsers visible ahead of unopened accounts", () => {
  const account = { ...shared, origin: "account" as const, accounts: [member(fox)] };
  const machines = [{ machine_id: "ovh", guarded: true }];
  const rows = sidebarBrowsers({
    status: "ready",
    list: list(),
    index: [
      { ...account, id: fox, label: "Unopened", pinned: true, pinned_machine: "ovh" },
      shared,
      { ...account, id: lynx, label: "Placed", machines },
      {
        ...account,
        id: "disabled",
        label: "API",
        accounts: [{ ...member(fox), browser_enabled: false }],
      },
      { ...account, id: "active", label: "Active", state: "starting" },
      { ...shared, origin: "general", id: "brw-abc123", label: "Docs", accounts: [], machines },
    ],
  });
  const { primary, other, running } = browserGroups(rows);
  assertEquals(
    primary.map((r) => r.label),
    ["Active", "Team", "Placed", "Docs"],
  );
  assertEquals(
    other.map((r) => r.label),
    ["Unopened", "API"],
  );
  assertEquals(running, 1);
  assertEquals(panelDestination(undefined, []), "Not started");
  assertEquals(indexDestination(shared), "Not started");
  assertEquals(
    indexDestination({ ...account, machines: [{ machine_id: "ovh", guarded: false }] }),
    "OVH",
  );
  assertEquals(
    indexDestination({ ...account, pinned: true, pinned_machine: "ovh" }, [
      { id: "ovh", display_name: "Paris" },
    ]),
    "Paris only",
  );
});
