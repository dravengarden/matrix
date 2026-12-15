import { SubscriptionBrowserActions } from "../SubscriptionBrowserActions";
import { AccountOrigin, SharedOrigin } from "./StandaloneBrowserTile.stories";
import { createElement } from "react";
import { test } from "bun:test";
import { renderToStaticMarkup } from "react-dom/server";
import { assert, assertEquals } from "../../../tools/test-assert.ts";
import { controlsFor, type ViewerControls } from "../machineBrowser/browserChrome";
import { INITIAL_BROWSER_MODEL } from "../machineBrowser/browserModel";
import { clipboardMenuItems } from "../machineBrowser/useBrowserChrome";
import { CreateBrowserFields, type CreateBrowserState } from "./CreateBrowserFields";
import { DefaultMachine } from "./CreateBrowserFields.stories";
import type { SessionListRowsContext } from "../sessions/SessionListRows";
import { buildSessionListRowStyles } from "../sessions/sessionListRowStyles";
import { SidebarBrowserRow } from "./SidebarBrowserRow";
import { StandaloneBrowserTouch } from "./StandaloneBrowserTouch";

const noop = () => {};

test("Start page and Machine use the static Create field on Desktop and retain mobile errors", () => {
  const state: CreateBrowserState = {
    available: true,
    machines: ["ovh", "hawk"],
    machine: "ovh",
    guarded: false,
    setMachine: noop,
    startPage: "",
    setStartPage: noop,
    startUrlInvalid: false,
    defaultLabel: "Browser 1",
    blocked: null,
    ready: true,
    reset: noop,
    create: async () => {
      throw new Error("unexpected create");
    },
  };
  const desktop = renderToStaticMarkup(
    createElement(CreateBrowserFields, { desktop: true, state, disabled: false }),
  );
  assertEquals(desktop.match(/data-cockpit-field="true"/g)?.length, 2);
  assert(!desktop.includes("<fieldset"));
  assert(desktop.includes("Opened once, the first time the browser starts."));
  assert(desktop.includes("Runs on ovh"));
  const configured = renderToStaticMarkup(createElement(DefaultMachine));
  assert(configured.includes("Runs on beta"));
  assert(configured.includes('value="beta"'));
  const alternate = renderToStaticMarkup(
    createElement(CreateBrowserFields, {
      desktop: true,
      disabled: false,
      state: { ...state, machine: "hawk", guarded: true },
    }),
  );
  assert(
    alternate.includes("Traffic leaves from hawk; Claude and Anthropic sites are blocked there."),
  );
  assert(desktop.includes("Use one browser per signed-in account."));
  for (const desktop of [true, false]) {
    const error = renderToStaticMarkup(
      createElement(CreateBrowserFields, {
        desktop,
        disabled: false,
        state: { ...state, machines: ["ovh"], startPage: "http://", startUrlInvalid: true },
      }),
    );
    assert(error.includes("Use an https:// address."));
    assert(error.includes('aria-invalid="true"'));
    assert(!error.includes('role="combobox"'));
    assertEquals(error.includes("<fieldset"), !desktop);
  }
});

const id = "brw-abc123";
const target = {
  machine_id: "ovh",
  instance: { account_id: id, instance_id: "b-1", incarnation: 1 },
};
const viewer = { target, takeover: false, generation: 1 };

test("standalone touch tools bind only the browser stream and show no account commands", () => {
  const html = renderToStaticMarkup(
    createElement(StandaloneBrowserTouch, {
      id,
      label: "Research",
      touch: true,
      viewer,
      Viewer: (props) => {
        assertEquals(props.endpoint?.streamPath, "/api/browsers/brw-abc123/stream");
        assertEquals(props.account, id);
        assertEquals(props.touch, true);
        assertEquals(props.target, target);
        return null;
      },
      onState: noop,
      onEnded: noop,
      onNotice: noop,
      onClose: noop,
      onHibernate: noop,
    }),
  );
  assert(html.includes("Research · ovh"));
  for (const label of [
    "Show keyboard",
    "More browser actions",
    "Back",
    "Forward",
    "Reload",
    "Close browser",
  ]) {
    assert(html.includes(`aria-label="${label}"`));
  }
  assert(!html.includes("provider-accounts"));
  const model = { ...INITIAL_BROWSER_MODEL, viewer };
  const controls: ViewerControls = {
    account: id,
    target,
    attachmentId: "demo",
    chord: noop,
    paste: noop,
    openAddress: noop,
    toggleKeyboard: noop,
  };
  assertEquals(controlsFor(controls, id, model), controls);
  assertEquals(controlsFor({ ...controls, account: "another" }, id, model), undefined);
  assertEquals(
    controlsFor(
      { ...controls, target: { ...target, instance: { ...target.instance, incarnation: 2 } } },
      id,
      model,
    ),
    undefined,
  );
  const events: string[] = [];
  const items = clipboardMenuItems(
    1,
    true,
    () => events.push("paste"),
    () => events.push("copy"),
  );
  for (const item of items) item.onSelect();
  assertEquals(events, ["paste", "copy"]);
  assertEquals(clipboardMenuItems(0, false, noop, noop)[0]?.disabled, true);
});

test("mobile_browser_rows_offer_open_only", () => {
  for (const desktop of [false, true]) {
    const ctx = {
      desktop,
      styles: buildSessionListRowStyles(desktop, false),
      sortable: { registerItem: () => noop, itemStyle: () => ({}) },
    } as unknown as SessionListRowsContext;
    const html = renderToStaticMarkup(
      createElement(SidebarBrowserRow, {
        ctx,
        row: {
          kind: "browser",
          depth: 1,
          folder: "f",
          browser: {
            browser_id: id,
            label: "Research",
            origin: "general" as const,
            id: "brw-abc123",
            machines: [{ machine_id: "ovh", guarded: false }],
            pinned: false,
            pinned_machine: null,
            state: "attached",
            accounts: [],
            folder_id: "f",
            running: true,
            deleting: false,
          },
        },
      }),
    );
    assert(html.includes('data-workspace-kind="browser"'));
    assert(html.includes("Research"));
    assert(html.includes("Running · OVH"));
    assertEquals(html.includes('aria-label="Actions for Research"'), desktop);
  }
});

test("AccountOrigin renders an embedded pinned Stage without a Machine chooser", () => {
  const stage = renderToStaticMarkup(createElement(AccountOrigin));
  assert(stage.includes("data-machine-browser-stage"));
  assert(stage.includes("Finch"));
  assert(stage.includes("ALPHA only"));
  assert(stage.includes("Open browser"));
  assert(!stage.includes("data-machine-browser-chooser"));
  assert(!stage.includes("data-machine-browser-modal"));
});

test("SharedOrigin offers each member and warns about the destination guard", () => {
  const picker = renderToStaticMarkup(createElement(SharedOrigin));
  assert(
    picker.includes("Finch") && picker.includes("codex") && picker.includes("Browser enabled"),
  );
  assert(picker.includes("Fox") && picker.includes("grok") && picker.includes("Browser disabled"));
  assert(picker.includes("Claude and Anthropic sites are blocked"));
});

test("account cards show the linked browser and offer Open and Change", () => {
  const account = {
    id: "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee",
    label: "Finch",
    provider_id: "codex",
    enabled: true,
    browser_enabled: true,
  };
  for (const shared of [
    undefined,
    { share_id: "group", revision: 1, label: "Research", members: ["Finch"] },
  ]) {
    const html = renderToStaticMarkup(
      createElement(SubscriptionBrowserActions, {
        account,
        shared,
        owner: "owner",
        dataset: "d",
        disabled: false,
        save: async () => true,
        onSetBrowserEnabled: noop,
        snapshot: {
          dataset: { dataset_id: "d", user_id: "owner" },
          registry: { revision: 1, defaults: {}, accounts: [account] },
          browser_shares: [],
          machine_browser: "enabled",
          session_admission: "enabled",
        },
      }),
    );
    assert(html.includes(shared ? "Group Research" : "Browser · Finch"));
    assert(html.includes(">Open<"));
    assert(html.includes(">Change<"));
  }
});
