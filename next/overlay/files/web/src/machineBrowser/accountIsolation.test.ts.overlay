import { test } from "bun:test";
import { assertEquals } from "../../../tools/test-assert.ts";
import type { SubscriptionSnapshot } from "../subscriptionAccounts";
import {
  type BrowserRead,
  type BrowserStateEvent,
  type BrowserTarget,
  browserStreamUrl,
  createMachineBrowserApi,
  validBrowserRead,
} from "./api";
import {
  type AccountBrowserModel,
  INITIAL_BROWSER_MODEL,

  modelFor,
  pinnedMachine,
  readTicket,
  reduceAccountBrowser,
  reduceBrowser,
  resetTarget,
  shownTarget,
} from "./browserModel";
import {
  activeBrowserLink,
  linkEntry,
  linkRequiresControllerUpgrade,
  linkTarget,
  resumeBlockedByIdentity,
} from "./linkNavigation";
import { reconcileBinding } from "./shareRules";
import { type ViewerControls, addressCommand, chromeState, controlsFor } from "./browserChrome";
import type { KeyboardSink } from "./touchKeyboard";
import { bindTouchKeyboard } from "./touchKeyboardBridge";
import {
  accountBrowserEntry,
  linkBrowserOffered,
  machineChoices,
  needsMachineChoice,
} from "./entryRules";

const A = "11111111-2222-4333-8444-555555555555";
const B = "66666666-7777-4888-9999-000000000000";

function running(account: string, instance: string, incarnation: number): BrowserStateEvent {
  return {
    instance: { account_id: account, instance_id: instance, incarnation },
    state: "detached",
    profile_revision: 3,
    observed_at_ms: 1,
  };
}

const openA = { machine_id: "hawk", state: running(A, "b-aaaaaaaaaaaaaaaaaaaaaaaa", 7) };
const openB = { machine_id: "ovh", state: running(B, "b-bbbbbbbbbbbbbbbbbbbbbbbb", 2) };

test("opening account A's panel then account B's never carries A's browser into B", () => {
  let state: AccountBrowserModel = { account: A, model: INITIAL_BROWSER_MODEL };
  const send = (account: string, event: Parameters<typeof reduceAccountBrowser>[1]) => {
    state = reduceAccountBrowser(state, event);
    return modelFor(state, account);
  };
  // A opens on hawk, the viewer mounts and the remote browser copies text.
  send(A, { kind: "event", account: A, event: { type: "busy", action: "open" } });
  send(A, {
    kind: "event",
    account: A,
    event: { type: "result", action: "open", result: openA, now: 1 },
  });
  let a = send(A, {
    kind: "event",
    account: A,
    event: { type: "remote_clipboard", text: "secret-of-A", now: 1 },
  });
  assertEquals(shownTarget(a)?.machine_id, "hawk");
  assertEquals(a.clips?.items[0]?.text, "secret-of-A");

  // Before the panel is bound to B, B is shown nothing of A's.
  assertEquals(modelFor(state, B), INITIAL_BROWSER_MODEL);
  let b = send(B, { kind: "bind", account: B });
  assertEquals(b, INITIAL_BROWSER_MODEL);
  assertEquals(b.clips, undefined);
  assertEquals(shownTarget(b), undefined);
  // B's first read is not pinned to A's Machine, and nothing can be reset
  // or commanded with A's revision or instance.
  assertEquals(pinnedMachine(b), undefined);
  assertEquals(readTicket({ current: 0 }, () => b).pinned, undefined);
  assertEquals(resetTarget(b.read), undefined);

  // Late answers and viewer callbacks of A are discarded, not applied to B.
  for (const event of [
    { type: "result", action: "open", result: openA, now: 2 },
    { type: "read", read: { ...openA, placements: [], admission: null }, now: 2 },
    { type: "stream_state", state: openA.state },
    { type: "remote_clipboard", text: "late-secret-of-A", now: 2 },
    { type: "attach", takeover: true },
  ] as const) {
    b = send(B, { kind: "event", account: A, event });
  }
  assertEquals(b, INITIAL_BROWSER_MODEL);

  // B's own open attaches only to B's browser, and the stream names B's
  // account, Machine, instance and incarnation.
  b = send(B, {
    kind: "event",
    account: B,
    event: { type: "result", action: "open", result: openB, now: 3 },
  });
  const target = shownTarget(b);
  assertEquals(target?.machine_id, "ovh");
  assertEquals(target?.instance.instance_id, "b-bbbbbbbbbbbbbbbbbbbbbbbb");
  assertEquals(b.clips, undefined);
  const url = new URL(
    browserStreamUrl(B, target!, { width: 800, height: 600, scale: 1 }, false, {
      protocol: "https:",
      host: "cowboy.test",
    }),
  );
  assertEquals(url.pathname, `/api/provider-accounts/${B}/browser/stream`);
  assertEquals(url.searchParams.get("machine_id"), "ovh");
  assertEquals(url.searchParams.get("instance_id"), "b-bbbbbbbbbbbbbbbbbbbbbbbb");
  assertEquals(url.searchParams.get("incarnation"), "2");

  // Returning to A starts A from nothing too: B's browser is not A's.
  a = send(A, { kind: "bind", account: A });
  assertEquals(a, INITIAL_BROWSER_MODEL);
  // Re-binding the bound account keeps its state.
  const before = state;
  send(A, { kind: "bind", account: A });
  assertEquals(state === before, true);
});

function snapshot(
  account: Partial<SubscriptionSnapshot["registry"]["accounts"][number]>,
  gate: "enabled" | "not_enabled" = "enabled",
): SubscriptionSnapshot {
  return {
    dataset: { dataset_id: "d", user_id: "u" },
    registry: {
      revision: 1,
      defaults: {},
      accounts: [{ id: A, provider_id: "claude-code", label: "Test", enabled: true, ...account }],
    },
    session_admission: "enabled",
    machine_browser: gate,
  };
}

test("usage-card entries follow the gate and the account's own enablement", () => {
  assertEquals(accountBrowserEntry(snapshot({ browser_enabled: true }), A).kind, "ready");
  const off = accountBrowserEntry(snapshot({ browser_enabled: true }, "not_enabled"), A);
  assertEquals(off.kind === "disabled" && !off.manage, true);
  const notEnabled = accountBrowserEntry(snapshot({}), A);
  assertEquals(notEnabled.kind === "disabled" && notEnabled.manage, true);
  assertEquals(
    accountBrowserEntry(snapshot({ browser_enabled: true, enabled: false }), A).kind,
    "disabled",
  );
  // Service-collected Provider cards (the legacy default account) and
  // accounts being revoked offer no browser.
  for (const id of ["anthropic", "openai", "default"]) {
    assertEquals(accountBrowserEntry(snapshot({ browser_enabled: true }), id).kind, "none");
  }
  assertEquals(
    accountBrowserEntry(snapshot({ browser_enabled: true, revoking: true }), A).kind,
    "none",
  );
  assertEquals(accountBrowserEntry(undefined, A).kind, "none");
});

// Retired legacy default card browser keys (UUID version 8).
const LYNX = "aaaaaaaa-bbbb-8ccc-8ddd-eeeeeeeeeeee";
const MOLE = "12345678-9abc-8def-9012-3456789abcde";

test("a retired legacy card offers no browser entry, even from an older Controller's listing", () => {
  // A Controller from before the retirement still lists the cards.
  const accounts = {
    ...snapshot({ browser_enabled: true }),
    legacy_browsers: [{ card: "anthropic", account_id: LYNX, providers: ["claude-code"], browser_enabled: true, available: true }],
  } as SubscriptionSnapshot;
  for (const id of ["anthropic", LYNX, "default"]) {
    assertEquals(accountBrowserEntry(accounts, id).kind, "none");
  }
  const named = accountBrowserEntry(accounts, A);
  assertEquals(named.kind === "ready" && named.account.id === A, true);
});

test("a legacy card's panel never shows another card's browser", () => {
  let state: AccountBrowserModel = { account: LYNX, model: INITIAL_BROWSER_MODEL };
  const openLynx = { machine_id: "ovh", state: running(LYNX, "b-llllllllllllllllllllllll", 1) };
  state = reduceAccountBrowser(state, {
    kind: "event",
    account: LYNX,
    event: { type: "result", action: "open", result: openLynx, now: 1 },
  });
  assertEquals(shownTarget(modelFor(state, LYNX))?.machine_id, "ovh");
  state = reduceAccountBrowser(state, { kind: "bind", account: MOLE });
  assertEquals(modelFor(state, MOLE), INITIAL_BROWSER_MODEL);
  state = reduceAccountBrowser(state, {
    kind: "event",
    account: LYNX,
    event: { type: "result", action: "open", result: openLynx, now: 2 },
  });
  assertEquals(modelFor(state, MOLE), INITIAL_BROWSER_MODEL);
  // A card signed out everywhere has no credential Machine: the owner chooses.
  const read: BrowserRead = {
    machine_id: null,
    state: null,
    placements: [],
    admission: null,
    choose_machine: true,
    capable_machines: [{ machine_id: "ovh" }],
  };
  assertEquals(needsMachineChoice(read), true);
});

test("a never-signed-in account chooses among the offered Machines", () => {
  const read: BrowserRead = {
    machine_id: null,
    state: null,
    placements: [],
    admission: null,
    choose_machine: true,
    capable_machines: [{ machine_id: "hawk" }, { machine_id: "ovh" }],
  };
  assertEquals(validBrowserRead(read), true);
  assertEquals(validBrowserRead({ ...read, capable_machines: [{}] }), false);
  assertEquals(validBrowserRead({ ...read, choose_machine: "yes" }), false);
  assertEquals(needsMachineChoice(read), true);
  assertEquals(needsMachineChoice({ ...read, choose_machine: false }), false);
  assertEquals(needsMachineChoice({ ...read, admission: "browser_not_enabled" }), false);
  assertEquals(needsMachineChoice(undefined), false);
  assertEquals(machineChoices(read, [{ id: "hawk", display_name: "Hawk" }]), [
    { id: "hawk", label: "Hawk" },
    { id: "ovh", label: "ovh" },
  ]);
});

test("a sign-in link is offered only for the account's admitted browser on the login's Machine", () => {
  const read: BrowserRead = {
    machine_id: null,
    state: null,
    placements: [],
    admission: null,
    choose_machine: true,
    capable_machines: [{ machine_id: "hawk" }],
  };
  assertEquals(linkBrowserOffered(read, "hawk"), true);
  // The login's Machine cannot run browsers now.
  assertEquals(linkBrowserOffered(read, "ovh"), false);
  // The same admission as the account cards.
  for (const admission of ["machine_browser_not_enabled", "browser_not_enabled"]) {
    assertEquals(linkBrowserOffered({ ...read, admission }, "hawk"), false);
  }
  assertEquals(linkBrowserOffered(undefined, "hawk"), false);
  // An account placed elsewhere keeps its browser there.
  const placement = (machine: string) => ({
    account_id: A,
    machine_id: machine,
    instance_id: "b-aaaaaaaaaaaaaaaaaaaaaaaa",
    profile_revision: 1,
    last_open_ms: 1,
  });
  const placed = { ...read, choose_machine: false, placements: [placement("ovh")] };
  assertEquals(linkBrowserOffered(placed, "hawk"), false);
  assertEquals(
    linkBrowserOffered({ ...placed, placements: [placement("ovh"), placement("hawk")] }, "hawk"),
    true,
  );
});

test("a link opens and navigates only this account's browser on the login's Machine", async () => {
  // The panel shows A's browser on ovh: the link for hawk opens there.
  const onOvh: BrowserRead = {
    ...openB,
    state: running(A, "b-aaaaaaaaaaaaaaaaaaaaaaaa", 7),
    placements: [],
    admission: null,
  };
  assertEquals(linkEntry(onOvh, "hawk"), "open");
  assertEquals(linkEntry(undefined, "hawk"), "open");
  assertEquals(linkEntry({ ...onOvh, machine_id: "hawk" }, "hawk"), "attach");
  const shownOnOvh = reduceBrowser(INITIAL_BROWSER_MODEL, { type: "read", read: onOvh, now: 1 });
  assertEquals(linkTarget(shownOnOvh, "hawk"), undefined);
  // Only the pinned open's answer, running on hawk AND stream-confirmed with
  // this device's attachment_id, receives the link.
  const opened = reduceBrowser(shownOnOvh, {
    type: "result",
    action: "open",
    result: openA,
    now: 2,
  });
  assertEquals(linkTarget(opened, "hawk"), undefined);
  const confirmedHawk = reduceBrowser(opened, {
    type: "stream_state",
    state: { ...openA.state, state: "attached", attachment_id: "att-hawk-1" },
  });
  assertEquals(linkTarget(confirmedHawk, "hawk"), {
    target: shownTarget(confirmedHawk)!,
    attachmentId: "att-hawk-1",
  });
  assertEquals(linkTarget(confirmedHawk, "hawk")?.target.instance.account_id, A);
  const starting = reduceBrowser(INITIAL_BROWSER_MODEL, {
    type: "result",
    action: "open",
    result: { machine_id: "hawk", state: { ...openA.state, state: "starting" } },
    now: 2,
  });
  assertEquals(linkTarget(starting, "hawk"), undefined);

  // Unpinned links (e.g. grok.com/?_s=usage) require a successful read, respect
  // Machine choice, wait for this device's confirmed attachment, and stay bound
  // to the browser identity captured at click time.
  assertEquals(linkEntry(undefined), undefined);
  const choosing: BrowserRead = {
    machine_id: null,
    state: null,
    placements: [],
    admission: null,
    choose_machine: true,
    capable_machines: [{ machine_id: "ovh" }],
  };
  assertEquals(linkEntry(choosing), undefined);
  assertEquals(linkEntry({ ...onOvh, state: { ...onOvh.state!, state: "starting" } }), undefined);
  assertEquals(linkEntry({ ...onOvh, state: { ...onOvh.state!, state: "hibernated" } }), "open");
  assertEquals(linkEntry(onOvh), "attach");
  // Share-capable Controllers without `navigate_identity_fenced` require an upgrade
  // before opening identity-bound links (avoids viewer open -> HTTP 422).
  assertEquals(linkRequiresControllerUpgrade({ ...onOvh, browser_identity: "own" }, "own"), true);
  assertEquals(linkRequiresControllerUpgrade({ ...onOvh, browser_identity: "own" }), true);
  assertEquals(
    linkRequiresControllerUpgrade(
      { ...onOvh, browser_identity: "own", navigate_identity_fenced: true },
      "own",
    ),
    false,
  );
  assertEquals(linkRequiresControllerUpgrade(onOvh), false);
  assertEquals(linkEntry({ ...onOvh, browser_identity: "own" }, undefined, "own"), undefined);
  const fencedOvh: BrowserRead = { ...onOvh, browser_identity: "own", navigate_identity_fenced: true };
  assertEquals(linkEntry({ ...fencedOvh, browser_identity: "share:s1:1" }, undefined, "own"), undefined);
  assertEquals(linkEntry(fencedOvh, undefined, "own"), "attach");
  const otherAttachedRead: BrowserRead = {
    ...onOvh,
    state: { ...onOvh.state!, state: "attached" },
  };
  assertEquals(linkEntry(otherAttachedRead), undefined);
  const otherAttached = reduceBrowser(INITIAL_BROWSER_MODEL, {
    type: "read",
    read: otherAttachedRead,
    now: 1,
  });
  assertEquals(linkTarget(otherAttached), undefined);
  // Detached or unconfirmed takeover must NOT navigate before stream_state confirms attachment_id.
  assertEquals(linkTarget(shownOnOvh), undefined);
  const takenOverPending = reduceBrowser(otherAttached, { type: "attach", takeover: true });
  assertEquals(linkTarget(takenOverPending), undefined);
  const takenOverConfirmed = reduceBrowser(takenOverPending, {
    type: "stream_state",
    state: { ...onOvh.state!, state: "attached", attachment_id: "att-ovh-2" },
  });
  assertEquals(linkTarget(takenOverConfirmed), {
    target: shownTarget(takenOverConfirmed)!,
    attachmentId: "att-ovh-2",
  });
  const takenOverFenced: typeof takenOverConfirmed = {
    ...takenOverConfirmed,
    read: { ...takenOverConfirmed.read!, browser_identity: "own", navigate_identity_fenced: true },
  };
  // On a share-capable Controller lacking navigate_identity_fenced, linkTarget refuses.
  assertEquals(
    linkTarget({ ...takenOverConfirmed, observedIdentity: "own" }, undefined, "own"),
    undefined,
  );
  // On a fenced Controller, linkTarget waits for a bound expected identity and refuses
  // when a snapshot reply advances the share revision before panel rebind.
  assertEquals(linkTarget(takenOverFenced, undefined, undefined), undefined);
  assertEquals(
    linkTarget({ ...takenOverFenced, observedIdentity: "share:s1:2" }, undefined, "share:s1:1"),
    undefined,
  );
  assertEquals(
    linkTarget({ ...takenOverFenced, observedIdentity: "own" }, undefined, "own"),
    { target: shownTarget(takenOverFenced)!, attachmentId: "att-ovh-2" },
  );
  assertEquals(linkTarget(starting), undefined);

  // Rebinding a sheet cancels every pending link (bound or pinned sign-in)
  // and suppresses reconnect steps before the rebind remounts the panel.
  const boundLink = { url: "https://grok.com/?_s=usage", expectedBrowser: "own" };
  const pinnedSignInLink = { url: "https://claude.ai/oauth/x", machine: "hawk" };
  const initialBinding = { identity: "own", epoch: 0 };
  assertEquals(activeBrowserLink(boundLink, initialBinding), boundLink);
  assertEquals(activeBrowserLink(pinnedSignInLink, initialBinding), pinnedSignInLink);
  const rebound = reconcileBinding(initialBinding, "share:s1:1");
  assertEquals(rebound.epoch, 1);
  assertEquals(activeBrowserLink(boundLink, rebound), undefined);
  assertEquals(activeBrowserLink(pinnedSignInLink, rebound), undefined);
  assertEquals(resumeBlockedByIdentity("own", "own"), false);
  assertEquals(resumeBlockedByIdentity("own", undefined), false);
  assertEquals(resumeBlockedByIdentity(undefined, "share:s1:1"), false);
  assertEquals(resumeBlockedByIdentity("own", "share:s1:1"), true);
  // Controller rollback to a share-capable build without fenced navigate blocks resume too.
  assertEquals(resumeBlockedByIdentity("own", "own", true), true);
  assertEquals(resumeBlockedByIdentity(undefined, undefined, true), true);

  // The calls: a tab open pinned to hawk, then a navigation fenced by this
  // viewer's confirmed attachment_id. No route names a login, and nothing reads a code back.
  const calls: { path: string; body: unknown }[] = [];
  const api = createMachineBrowserApi((path, init) => {
    calls.push({ path, body: JSON.parse(String(init.body)) });
    return Promise.resolve(new Response(JSON.stringify(openA), { status: 200 }));
  });
  const signal = new AbortController().signal;
  const confirmed = linkTarget(confirmedHawk, "hawk")!;
  await api.open(A, "d", { width: 800, height: 600, scale: 1 }, signal, "hawk");
  await api.navigate(
    A,
    "d",
    confirmed.target,
    "https://claude.ai/oauth/x",
    signal,
    confirmed.attachmentId,
    "own",
  );
  assertEquals(
    calls.map((call) => call.path),
    [`/api/provider-accounts/${A}/browser/open`, `/api/provider-accounts/${A}/browser/navigate`],
  );
  assertEquals(calls[0]?.body, {
    dataset: "d",
    width: 800,
    height: 600,
    scale: 1,
    machine_id: "hawk",
  });
  assertEquals(calls[1]?.body, {
    dataset: "d",
    machine_id: "hawk",
    instance: openA.state.instance,
    url: "https://claude.ai/oauth/x",
    attachment_id: "att-hawk-1",
    expected_browser: "own",
  });
  assertEquals("openSignIn" in api, false);
});

function recordingControls(account: string, target: BrowserTarget) {
  const chords: string[] = [];
  const pastes: string[] = [];
  let keyboard = 0;
  const controls: ViewerControls = {
    account,
    target,
    attachmentId: "att-1",
    chord: (chord) => chords.push(chord),
    toggleKeyboard: () => {
      keyboard += 1;
    },
    paste: (text) => pastes.push(text),
  };
  return { controls, chords, pastes, keyboard: () => keyboard };
}

test("toolbar key controls act only on the viewer of the shown account, Machine and instance", () => {
  let state: AccountBrowserModel = { account: A, model: INITIAL_BROWSER_MODEL };
  state = reduceAccountBrowser(state, {
    kind: "event",
    account: A,
    event: { type: "result", action: "open", result: openA, now: 1 },
  });
  const a = modelFor(state, A);
  const aTarget = shownTarget(a)!;
  const fromA = recordingControls(A, aTarget);
  // A's own mounted viewer drives A's toolbar.
  assertEquals(controlsFor(fromA.controls, A, a), fromA.controls);
  assertEquals(chromeState(a, true, 1).navigation, true);
  // A's late controls never drive B's panel, even before B has a viewer.
  state = reduceAccountBrowser(state, { kind: "bind", account: B });
  const b0 = modelFor(state, B);
  assertEquals(controlsFor(fromA.controls, B, b0), undefined);
  assertEquals(chromeState(b0, false, 1).navigation, false);
  state = reduceAccountBrowser(state, {
    kind: "event",
    account: B,
    event: { type: "result", action: "open", result: openB, now: 2 },
  });
  const b = modelFor(state, B);
  assertEquals(controlsFor(fromA.controls, B, b), undefined);
  // Controls claiming B but bound to A's instance, or to an older
  // incarnation of B's browser, are refused too.
  assertEquals(controlsFor(recordingControls(B, aTarget).controls, B, b), undefined);
  const bTarget = shownTarget(b)!;
  const older = { ...bTarget, instance: { ...bTarget.instance, incarnation: 1 } };
  assertEquals(controlsFor(recordingControls(B, older).controls, B, b), undefined);
  const otherMachine = { ...bTarget, machine_id: "hawk" };
  assertEquals(controlsFor(recordingControls(B, otherMachine).controls, B, b), undefined);
  const fromB = recordingControls(B, bTarget);
  controlsFor(fromB.controls, B, b)?.chord("back");
  assertEquals(fromB.chords, ["back"]);
  assertEquals(fromA.chords, []);
  // Once B's viewer is gone, its controls drive nothing.
  const detached = reduceBrowser(b, { type: "detach" });
  assertEquals(controlsFor(fromB.controls, B, detached), undefined);
});

test("the address bar navigates only the running browser this account's panel shows", async () => {
  // Nothing shown or not running: no navigation, an inline reason instead.
  assertEquals(addressCommand(INITIAL_BROWSER_MODEL, B, "example.com").kind, "error");
  const hibernated = reduceBrowser(INITIAL_BROWSER_MODEL, {
    type: "read",
    read: {
      machine_id: "ovh",
      state: {
        ...running(B, "", 0),
        instance: { account_id: B, instance_id: "", incarnation: 0 },
        state: "hibernated",
      },
      placements: [],
      admission: null,
    },
    now: 1,
  });
  assertEquals(addressCommand(hibernated, B, "https://example.com").kind, "error");
  assertEquals(chromeState(hibernated, false, 1).address, false);
  // B's panel with B's viewer: the command names B's Machine and instance.
  const b = reduceBrowser(INITIAL_BROWSER_MODEL, {
    type: "result",
    action: "open",
    result: openB,
    now: 2,
  });
  const command = addressCommand(b, B, "example.com/path");
  assertEquals(command, {
    kind: "navigate",
    url: "https://example.com/path",
    target: shownTarget(b)!,
  });
  // The same model offered under A's identity is refused: the instance
  // belongs to B.
  assertEquals(addressCommand(b, A, "https://example.com").kind, "error");
  // A poll answering for another Machine never redirects the address bar
  // away from the mounted viewer's browser.
  const polled = reduceBrowser(b, {
    type: "read",
    read: {
      ...openA,
      state: running(B, "b-cccccccccccccccccccccccc", 9),
      placements: [],
      admission: null,
    },
    now: 3,
  });
  const after = addressCommand(polled, B, "https://example.com");
  assertEquals(after.kind === "navigate" && after.target.machine_id, "ovh");
  // While a command is in flight nothing else is sent.
  assertEquals(
    addressCommand(reduceBrowser(b, { type: "busy", action: "snapshot" }), B, "https://example.com")
      .kind,
    "error",
  );
  // The wire call names exactly B's account, Machine and instance.
  const calls: { path: string; body: unknown }[] = [];
  const api = createMachineBrowserApi((path, init) => {
    calls.push({ path, body: JSON.parse(String(init.body)) });
    return Promise.resolve(new Response(JSON.stringify(openB), { status: 200 }));
  });
  if (command.kind !== "navigate") throw new Error("expected a navigation");
  await api.navigate(B, "d", command.target, command.url, new AbortController().signal);
  assertEquals(calls, [
    {
      path: `/api/provider-accounts/${B}/browser/navigate`,
      body: {
        dataset: "d",
        machine_id: "ovh",
        instance: openB.state.instance,
        url: "https://example.com/path",
      },
    },
  ]);
});

/** One mounted viewer's keyboard path: its overlay and its session. */
function mountedKeyboard() {
  const area = Object.assign(new EventTarget(), { value: "" });
  const sent: string[] = [];
  const sink: KeyboardSink = {
    sendKey: (action) => sent.push(String.fromCodePoint(action.keysym)),
    pasteText: (text) => sent.push(`paste:${text}`),
    setFocusOnClick: () => {},
  };
  // The viewer's session ref: cleared when the viewer unmounts.
  let session: KeyboardSink | undefined = sink;
  const unbind = bindTouchKeyboard(
    area,
    () => session,
    () => {},
  );
  const type = (text: string): void => {
    area.value = text;
    area.dispatchEvent(Object.assign(new Event("input"), { isComposing: false }));
  };
  const unmount = (): void => {
    session = undefined;
    unbind();
  };
  return { type, sent, unmount };
}

test("keyboard overlay input and pastes reach only the viewer of the shown account, Machine and instance", () => {
  let state: AccountBrowserModel = { account: A, model: INITIAL_BROWSER_MODEL };
  state = reduceAccountBrowser(state, {
    kind: "event",
    account: A,
    event: { type: "result", action: "open", result: openA, now: 1 },
  });
  const a = modelFor(state, A);
  const fromA = recordingControls(A, shownTarget(a)!);
  const keyboardA = mountedKeyboard();
  // Each overlay feeds only the session of the viewer that owns it.
  keyboardA.type("Hi");
  keyboardA.type("你好");
  assertEquals(keyboardA.sent, ["H", "i", "paste:你好"]);
  // B's panel replaces A's: A's viewer unmounts and its overlay goes quiet.
  keyboardA.unmount();
  keyboardA.type("late");
  assertEquals(keyboardA.sent, ["H", "i", "paste:你好"]);
  state = reduceAccountBrowser(state, { kind: "bind", account: B });
  state = reduceAccountBrowser(state, {
    kind: "event",
    account: B,
    event: { type: "result", action: "open", result: openB, now: 2 },
  });
  const b = modelFor(state, B);
  // A's controls never toggle B's keyboard nor paste into B's browser.
  assertEquals(controlsFor(fromA.controls, B, b), undefined);
  controlsFor(fromA.controls, B, b)?.paste("secret");
  controlsFor(fromA.controls, B, b)?.toggleKeyboard();
  assertEquals(fromA.pastes, []);
  assertEquals(fromA.keyboard(), 0);
  assertEquals(chromeState(b, false, 1).keyboard, false);
  assertEquals(chromeState(b, false, 1).paste, false);
  // B's own viewer, bound to B's Machine and instance, receives them.
  const fromB = recordingControls(B, shownTarget(b)!);
  const keyboardB = mountedKeyboard();
  controlsFor(fromB.controls, B, b)?.paste("code 123");
  controlsFor(fromB.controls, B, b)?.toggleKeyboard();
  keyboardB.type("ok");
  assertEquals(fromB.pastes, ["code 123"]);
  assertEquals(fromB.keyboard(), 1);
  assertEquals(keyboardB.sent, ["o", "k"]);
  assertEquals(keyboardA.sent, ["H", "i", "paste:你好"]);
  // An older incarnation's viewer of B is refused the paste too.
  const older = shownTarget(b)!;
  const stale = recordingControls(B, { ...older, instance: { ...older.instance, incarnation: 1 } });
  controlsFor(stale.controls, B, b)?.paste("secret");
  assertEquals(stale.pastes, []);
});
