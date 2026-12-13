/** The panel an account card opens for its Machine browser: the remote page
 * filling the frame; the remote Chromium shows its own address bar and tabs.
 * Mobile is an edge-to-edge cover whose frame starts right below the status
 * bar, with the identity line and a bottom toolbar (Close, Back, Forward,
 * Reload, Keyboard, menu) under it; Desktop is a large workbench with a slim
 * identity row, the menu and an explicit full-screen mode.
 * See docs/machine-browser.md, "Viewer (core web)". */
import { destinationLabel, pinnedLabel } from "../standaloneBrowser/destination";
import { Box } from "@mui/material";
import { type RefObject, useCallback, useEffect, useRef, useState } from "react";
import { RetirePlacements } from "./RetirePlacements";
import { Sheet } from "../Sheet";
import { useMachineBrowserMachines } from "./useMachineBrowserMachines";
import { useSurfaceProfile } from "../surface/SurfaceProfile";
import {
  type BrowserTarget,
  type BrowserViewport,
  browserReasonText,
  browserStateLabel,
  browserViewport,
} from "./api";
import {
  type BrowserChromeState,
  type ViewerControls,
  attachedStopTime,
  capWarningDelay,
  capWarningText,
  retryOffered,
} from "./browserChrome";
import type { ConfirmKind } from "./confirmation";
import { type BrowserCommands, useBrowserConfirm } from "./MachineBrowserActions";
import { Identity } from "./MachineBrowserAddressBar";
import { DesktopBrowserModal } from "./DesktopBrowserModal";
import { BrowserFrame, type BrowserFrameProps } from "./MachineBrowserFrame";
import { BrowserMenu, type BrowserMenuItem, MobileBrowserToolbar } from "./MachineBrowserToolbar";
import { devicePortrait, useTouchInput } from "./inputProfile";
import { clipboardMenuItems, useBrowserChrome } from "./useBrowserChrome";
import { useDevicePaste } from "./MachineBrowserPaste";
import { useRemoteClipboard } from "./MachineBrowserClipboard";
import {
  type BrowserModel,
  RESUME_FAILED,
  RESUME_OTHER_DEVICE,
  autoEntry,
  resetTarget,
  resumeStep,
} from "./browserModel";
import {
  type BrowserLink,
  activeBrowserLink,
  linkEntry,
  linkRequiresControllerUpgrade,
  linkTarget,
  resumeBlockedByIdentity,
} from "./linkNavigation";
import {
  type SharedBrowser,
  type EntryLatch,
  type IdentityBinding,
  identityRequiredFor,
  inventoryBrowserIdentity,
  newEntryLatch,
  panelShared,
  reconcileBinding,
  sharedIdentityLabel,
  takeLatch,
} from "./shareRules";
import {
  type ViewerPurpose,
  canDetachHiddenViewer,
  usePageVisible,
  useViewerVisibility,
} from "./viewerVisibility";
import { useSharedBrowser } from "./useSharedBrowser";
import type { SubscriptionSnapshot } from "../subscriptionAccounts";
import { type MachineBrowserController, useMachineBrowser } from "./useMachineBrowser";

export interface MachineBrowserSheetProps {
  open: boolean;
  onClose: () => void;
  account: {
    id: string;
    label: string;
    browserEnabled: boolean;
  };
  owner: string;
  dataset: string;
  /** Open or attach as soon as the state is known. */
  autoOpen?: boolean | undefined;
  /** The identity selected in the browser index. Never follow a member to a different profile. */
  workspaceIdentity?: string;
  /** Verification links use ordinary tab units, but must stay attached. */
  purpose?: ViewerPurpose | undefined;
  /** A link to show once in the account's ordinary tab browser: when
   * `machine` is named (for example a Provider sign-in's verification URL),
   * opens are pinned to that Machine; without `machine` (for example a
   * vendor usage/reset page), the account's ordinary placement or Machine
   * choice is used, bound to `expectedBrowser` when supplied. Nothing flows
   * back: the panel never reads or fills anything for the caller. */
  link?: BrowserLink | undefined;
  onEnableBrowser?: (() => void) | undefined;
  /** The enablement write is pending elsewhere. */
  enabling?: boolean | undefined;
}

/** Commands over the controller; the screen mode is chosen from the frame
 * and the device orientation at the moment of the request. `pinned` keeps
 * every open on that Machine. */
export function browserCommands(
  browser: MachineBrowserController,
  areaRef: RefObject<HTMLDivElement | null>,
  touch: boolean,
  link: BrowserLink | undefined,
  entry: EntryLatch,
  linkUpgradeRequired = false,
  workspaceIdentity?: string,
): BrowserCommands {
  const viewportNow = (): BrowserViewport => {
    const rect = areaRef.current?.getBoundingClientRect();
    return browserViewport(
      rect?.width || globalThis.innerWidth,
      rect?.height || globalThis.innerHeight - 160,
      { touch, portrait: devicePortrait() },
    );
  };
  const { dispatch } = browser;
  return {
    open: (machine, expected) => {
      entry.autoOpened = true;
      browser.open(
        viewportNow(),
        link?.machine ?? machine,
        link?.expectedBrowser ?? workspaceIdentity ?? expected,
      );
    },
    attach: (takeover, target) => {
      entry.autoOpened = true;
      dispatch({ type: "attach", takeover, target });
    },
    detach: () => dispatch({ type: "detach" }),
    hibernate: browser.hibernate,
    snapshot: browser.snapshot,
    reset: browser.reset,
    restart: (target) => {
      if (!linkUpgradeRequired) browser.restart(viewportNow(), target);
    },
    refresh: browser.refresh,
    dismiss: () => dispatch({ type: "dismiss" }),
    notice: (message) => dispatch({ type: "notice", message }),
  };
}

/** Open or attach once when asked to, and show a link once in the running
 * browser on its Machine only. */
function useAutoEntry(
  props: MachineBrowserSheetProps & { entry: EntryLatch; boundIdentity: string | undefined },
  browser: MachineBrowserController,
  commands: BrowserCommands,
): void {
  const { open, link, autoOpen = false, boundIdentity } = props;
  const { model } = browser;
  const state = model.read?.state ?? null;
  const commandsRef = useRef(commands);
  commandsRef.current = commands;
  const latch = props.entry;
  const expectedIdentity = link?.expectedBrowser ?? boundIdentity;
  const readyToAutoOpen =
    (autoOpen || link !== undefined) &&
    open &&
    model.loaded &&
    model.read !== undefined &&
    !model.busy &&
    !model.read.admission;
  useEffect(() => {
    if (
      !readyToAutoOpen ||
      (props.workspaceIdentity &&
        (model.read?.browser_identity !== props.workspaceIdentity ||
          (model.read.choose_machine && !model.read.pinned && !state)))
    )
      return;
    const entry = link
      ? linkEntry(model.read, link.machine, expectedIdentity)
      : autoEntry(state?.state);
    if (entry === undefined || !takeLatch(latch, "autoOpened")) return;
    if (entry === "attach") commandsRef.current.attach(false);
    else commandsRef.current.open();
  }, [readyToAutoOpen, expectedIdentity, latch, link, model.read, state, props.workspaceIdentity]);
  const shownLink =
    link && !model.busy ? linkTarget(model, link.machine, expectedIdentity) : undefined;
  useEffect(() => {
    if (!link || !shownLink || !takeLatch(latch, "linked")) return;
    browser.navigate(link.url, shownLink.target, shownLink.attachmentId, expectedIdentity);
  }, [browser, expectedIdentity, latch, link, shownLink]);
}

/** Reconnect after a dropped viewer (`resumeStep`), only while the panel is
 * open and the page visible: a backgrounded app reconnects when it
 * returns. Each step waits for a new read; another device's display is
 * never taken over. */
function useResume(
  open: boolean,
  browser: MachineBrowserController,
  commands: BrowserCommands,
  boundIdentity: string | undefined,
  linkUpgradeRequired: boolean,
): void {
  const { model, dispatch } = browser;
  const visible = usePageVisible();
  const identity = model.observedIdentity ?? model.read?.browser_identity;
  const blocked = resumeBlockedByIdentity(boundIdentity, identity, linkUpgradeRequired);
  const step = open && visible && !blocked ? resumeStep(model, Date.now()) : undefined;
  const machine = model.resume?.target.machine_id;
  // Why the browser is not reopened: the stop's own reason.
  const stopped = useRef("");
  stopped.current = browserReasonText(model.read?.state?.reason) ?? "The browser was hibernated.";
  const commandsRef = useRef(commands);
  commandsRef.current = commands;
  useEffect(() => {
    switch (step) {
      case "attach":
        commandsRef.current.attach(false);
        break;
      case "reclaim":
        commandsRef.current.attach(true);
        break;
      case "open":
        commandsRef.current.open(machine, identity);
        break;
      case "other_device":
        dispatch({ type: "resume_end", message: RESUME_OTHER_DEVICE });
        break;
      case "stopped":
        dispatch({ type: "resume_end", message: stopped.current });
        break;
      case "give_up":
        dispatch({ type: "resume_end", message: RESUME_FAILED });
        break;
      default:
        break;
    }
  }, [step, machine, identity, dispatch]);
}

/** Tell the owner shortly before the browser this device is attached to
 * reaches its runtime cap, once per attachment and stop time; the notice
 * goes with the attachment (Stop viewing, a takeover, the panel closing). */
function useCapWarning(open: boolean, browser: MachineBrowserController): void {
  const { model, dispatch } = browser;
  const stopsAt = open
    ? attachedStopTime(model.read?.state ?? null, model.viewer?.attachmentId)
    : undefined;
  const notice = useRef(model.notice);
  notice.current = model.notice;
  useEffect(() => {
    if (stopsAt === undefined) return undefined;
    let shown: string | undefined;
    const timer = setTimeout(
      () => {
        shown = capWarningText(stopsAt, Date.now());
        dispatch({ type: "notice", message: shown });
      },
      capWarningDelay(stopsAt, Date.now()),
    );
    return () => {
      clearTimeout(timer);
      // Only this warning is withdrawn, never a notice that replaced it.
      if (shown !== undefined && notice.current === shown) {
        dispatch({ type: "notice", message: "" });
      }
    };
  }, [stopsAt, dispatch]);
}

export function browserMenuItems({
  model,
  chrome,
  commands,
  ask,
  onPaste,
  onClipboard,
  onClose,
}: {
  model: BrowserModel;
  chrome: BrowserChromeState;
  commands: BrowserCommands;
  ask: (kind: ConfirmKind) => void;
  /** Opens the paste sheet; runs inside the menu tap. */
  onPaste: () => void;
  onClipboard: () => void;
  onClose: () => void;
}): BrowserMenuItem[] {
  const held = model.clips?.items.length ?? 0;
  const items: (BrowserMenuItem | false)[] = [
    {
      key: "hibernate",
      label: "Hibernate…",
      disabled: !chrome.hibernate,
      onSelect: () => ask("hibernate"),
    },
    {
      key: "snapshot",
      label: "Save snapshot",
      disabled: !chrome.snapshot,
      onSelect: commands.snapshot,
    },
    chrome.restart && {
      key: "restart",
      label: "Restart for this screen…",
      onSelect: () => ask("restart"),
    },
    model.viewer !== undefined && {
      key: "detach",
      label: "Stop viewing",
      disabled: !chrome.detach,
      onSelect: commands.detach,
    },
    {
      key: "reset",
      label: "Reset profile…",
      destructive: true,
      disabled: !chrome.reset,
      onSelect: () => ask("reset"),
    },
    ...clipboardMenuItems(held, chrome.paste, onPaste, onClipboard),
    {
      key: "refresh",
      label: "Refresh state",
      group: true,
      disabled: !chrome.refresh,
      onSelect: commands.refresh,
    },
    { key: "close", label: "Close", onSelect: onClose },
  ];
  return items.filter((item): item is BrowserMenuItem => item !== false);
}

/** The panel of a card's browser, re-bound whenever the card's browser
 * identity changes (it joins, leaves or moves between shared groups): the
 * model, viewer and any open confirmation of the former browser are gone.
 * Sharing metadata comes from one source for every opener. */
export function MachineBrowserSheet(props: MachineBrowserSheetProps): React.JSX.Element {
  const { shared, snapshot } = useSharedBrowser(props.account.id);
  return <MachineBrowserSheetView {...props} shared={shared} snapshot={snapshot} />;
}

/** Shared-inventory wiring of `MachineBrowserSheet`, exported for direct
 * legacy-inventory binding tests without mocking the shared subscription store. */
export function MachineBrowserSheetView(
  props: MachineBrowserSheetProps & {
    shared: SharedBrowser | undefined;
    snapshot: SubscriptionSnapshot | undefined;
    Panel?: React.ComponentType<MachineBrowserPanelProps> | undefined;
  },
): React.JSX.Element {
  const { shared, snapshot, Panel = MachineBrowserPanel, ...sheetProps } = props;
  // Only bind from an inventory that advertises sharing (`browser_shares`
  // present); a pre-share Controller must not have `"own"` synthesized locally.
  const inventoryIdentity =
    sheetProps.workspaceIdentity ?? inventoryBrowserIdentity(snapshot, shared);
  // One binding for the inventory's and the reads' view of the browser
  // identity: the first one binds, an equal one (from either source) keeps
  // the panel, another one re-binds it.
  const [binding, setBinding] = useState<IdentityBinding>(() => ({
    identity: sheetProps.link?.expectedBrowser ?? inventoryIdentity,
    epoch: 0,
  }));
  const observe = useCallback(
    (identity: string | undefined) => setBinding((old) => reconcileBinding(old, identity)),
    [],
  );
  useEffect(() => observe(inventoryIdentity), [inventoryIdentity, observe]);
  // The link-opening action is consumed once per sheet, above the keyed
  // panel: a re-bound panel never opens or navigates the link again, and an
  // identity-bound link is cancelled when the browser identity changes.
  const [entry] = useState(newEntryLatch);
  const activeLink = activeBrowserLink(sheetProps.link, binding);
  return (
    <Panel
      key={binding.epoch}
      {...sheetProps}
      link={activeLink}
      boundIdentity={binding.identity}
      entry={entry}
      shared={shared}
      snapshot={snapshot}
      onIdentity={observe}
    />
  );
}

/** The panel's sharing state: the identity binding, what the Service says
 * about the share, and confirmations and Reset bound to that identity. */
function usePanelSharing(
  props: {
    shared: SharedBrowser | undefined;
    snapshot: SubscriptionSnapshot | undefined;
    onIdentity: (identity: string | undefined) => void;
  },
  model: BrowserModel,
  commands: BrowserCommands,
  uiChrome: BrowserChromeState,
) {
  const identity = model.observedIdentity ?? model.read?.browser_identity;
  const { onIdentity } = props;
  useEffect(() => onIdentity(identity), [identity, onIdentity]);
  const shared = panelShared(model.read, props.snapshot, props.shared);
  // Resets name the identity unless a loaded inventory proves the Service
  // predates shared profiles.
  const identityRequired = identityRequiredFor(props.snapshot);
  const confirm = useBrowserConfirm(
    model,
    model.read?.state ?? null,
    commands,
    shared,
    identityRequired,
  );
  const chrome = {
    ...uiChrome,
    reset: uiChrome.reset && resetTarget(model.read, identityRequired) !== undefined,
  };
  return { shared, confirm, sharedChrome: chrome };
}

export interface MachineBrowserPanelProps extends MachineBrowserSheetProps {
  shared: SharedBrowser | undefined;
  snapshot: SubscriptionSnapshot | undefined;
  onIdentity: (identity: string | undefined) => void;
  boundIdentity: string | undefined;
  entry: EntryLatch;
}

function usePanelAttachment(
  props: MachineBrowserPanelProps,
  browser: MachineBrowserController,
  commands: BrowserCommands,
  areaRef: RefObject<HTMLDivElement | null>,
  linkUpgradeRequired: boolean,
) {
  const { model } = browser;
  const hiddenTarget = useRef<BrowserTarget | undefined>(undefined);
  const { refresh } = browser;
  const pending = model.resume;
  useEffect(() => {
    // Wait for the reducer to bind reads to the original Machine.
    if (pending && pending.target === hiddenTarget.current && !pending.fresh) {
      hiddenTarget.current = undefined;
      refresh();
    }
  }, [pending, refresh]);
  useViewerVisibility(
    areaRef,
    canDetachHiddenViewer(props.open, props.purpose),
    () => {
      if (!model.viewer) return false;
      hiddenTarget.current = model.viewer.target;
      commands.detach();
      return true;
    },
    () => {
      const identity = model.observedIdentity ?? model.read?.browser_identity;
      if (
        !model.viewer &&
        !model.busy &&
        !resumeBlockedByIdentity(props.boundIdentity, identity, linkUpgradeRequired)
      ) {
        const target = hiddenTarget.current;
        if (target) browser.dispatch({ type: "resume_hidden", target, now: Date.now() });
      }
    },
  );
  useAutoEntry(props, browser, commands);
  useResume(props.open, browser, commands, props.boundIdentity, linkUpgradeRequired);
}

function usePanelFrame(props: MachineBrowserPanelProps) {
  const { open, onClose, account, owner, dataset, link, enabling = false } = props;
  const surface = useSurfaceProfile();
  const desktop = surface.kind === "desktop";
  // Input follows neko's touch rule; the layout follows the surface.
  const touch = useTouchInput(!desktop);
  const machines = useMachineBrowserMachines();
  const browser = useMachineBrowser({
    account: account.id,
    dataset,
    owner,
    active: open,
    browserEnabled: account.browserEnabled,
  });
  const { model } = browser;
  const areaRef = useRef<HTMLDivElement | null>(null);
  const state = model.read?.state ?? null;
  const machineId = model.read?.machine_id ?? model.read?.placements[0]?.machine_id ?? null;
  const machineName = machineId
    ? machines.find((machine) => machine.id === machineId)?.display_name || machineId
    : "no Machine yet";
  const machineLabel = model.read?.pinned
    ? pinnedLabel(model.read.pinned_machine)
    : destinationLabel(
        machineName,
        !!machineId && !!model.read?.guarded_machines?.includes(machineId),
      );
  const linkUpgradeRequired =
    link !== undefined &&
    linkRequiresControllerUpgrade(model.read, link.expectedBrowser ?? props.boundIdentity);
  const commands = browserCommands(
    browser,
    areaRef,
    touch,
    link,
    props.entry,
    linkUpgradeRequired,
    props.workspaceIdentity,
  );
  usePanelAttachment(props, browser, commands, areaRef, linkUpgradeRequired);
  useCapWarning(open, browser);
  const ui = useBrowserChrome(account.id, model);
  const paste = useDevicePaste(ui.controls);
  const clipboard = useRemoteClipboard(model, browser.dispatch);
  // Copies are held while the panel is open; closing it forgets them.
  const { dispatch } = browser;
  useEffect(() => {
    if (!open) dispatch({ type: "clips_clear" });
  }, [open, dispatch]);
  // The Service's read names the browser a reset deletes; before it
  // arrives the inventory's view stands in.
  const { shared, confirm, sharedChrome } = usePanelSharing(props, model, commands, ui.chrome);
  const chrome = linkUpgradeRequired ? { ...sharedChrome, restart: false } : sharedChrome;
  const menu = (
    <BrowserMenu
      touch={!desktop}
      upward={!desktop}
      items={browserMenuItems({
        model,
        chrome,
        commands,
        ask: confirm.ask,
        onPaste: paste.start,
        onClipboard: clipboard.openSheet,
        onClose,
      })}
    />
  );
  const chord = (value: Parameters<ViewerControls["chord"]>[0]): void => ui.controls?.chord(value);
  const pinned = link?.machine !== undefined || model.read?.pinned === true;
  const frameProps: BrowserFrameProps = {
    areaRef,
    browser,
    account,
    machineLabel,
    touch,
    link: link !== undefined,
    linkUpgradeRequired,
    pinned,
    retry: !linkUpgradeRequired && retryOffered(model, pinned),
    commands,
    enabling,
    onEnableBrowser: props.onEnableBrowser,
    onConfirm: confirm.ask,
    onControls: ui.setPublished,
    onKeyboard: ui.setKeyboardOpen,
    shared,
    overlay: clipboard.prompt,
  };
  const identity = {
    accountLabel: shared ? sharedIdentityLabel(shared) : account.label,
    machineLabel,
    status: model.loaded ? browserStateLabel(state?.state) : "Loading",
    shared: shared !== undefined,
  };
  return {
    identity,
    chrome,
    frameProps,
    chord,
    menu,
    desktop,
    ui,
    dialogs: (
      <>
        {confirm.dialog}
        {paste.dialog}
        {clipboard.dialog}
      </>
    ),
  };
}

function MachineBrowserPanel(props: MachineBrowserPanelProps): React.JSX.Element {
  const { account, dataset, open, onClose } = props;
  const { identity, chrome, frameProps, chord, menu, desktop, ui, dialogs } = usePanelFrame(props);
  const { browser, touch } = frameProps;
  const { model } = browser;
  const observed = model.observedIdentity ?? model.read?.browser_identity;
  if (props.workspaceIdentity && model.read && props.workspaceIdentity !== observed)
    return (
      <Box role="status">
        This account’s browser changed. Reopen it from the Sessions tree.{" "}
        <button type="button" onClick={onClose}>
          Close
        </button>
      </Box>
    );
  const title = `Browser of ${account.label}`;
  const retire = <RetirePlacements browser={browser} dataset={dataset} account={account.id} />;
  if (desktop) {
    return (
      <DesktopBrowserModal
        embedded={!!props.workspaceIdentity}
        open={open}
        onClose={onClose}
        identity={identity}
        chrome={chrome}
        onChord={chord}
        menu={menu}
      >
        <Box
          data-machine-browser-sheet={account.id}
          sx={{ flex: 1, minHeight: 0, display: "flex", flexDirection: "column" }}
        >
          {retire}
          <BrowserFrame {...frameProps} />
        </Box>
        {dialogs}
      </DesktopBrowserModal>
    );
  }
  const content = (
    <>
      <Box
        data-machine-browser-sheet={account.id}
        sx={{
          flex: 1,
          minHeight: 0,
          display: "flex",
          flexDirection: "column",
          bgcolor: "background.default",
          // No top row: the frame starts right below the status bar.
          pt: props.workspaceIdentity
            ? 0
            : "var(--cowboy-system-top-clearance, env(safe-area-inset-top, 0px))",
        }}
      >
        {retire}
        <BrowserFrame {...frameProps} />
        <MobileBrowserToolbar
          chrome={{ ...ui.chrome, keyboard: ui.chrome.keyboard && touch }}
          keyboardOpen={ui.keyboardOpen}
          identity={<Identity {...identity} align="center" />}
          onChord={chord}
          onKeyboard={() => ui.controls?.toggleKeyboard()}
          onClose={onClose}
          menu={menu}
        />
      </Box>
      {dialogs}
    </>
  );
  // The mobile workspace route already owns its cover sheet.
  if (props.workspaceIdentity) return content;
  return (
    <Sheet
      open={open}
      onClose={onClose}
      title={title}
      cover
      fill
      forceSheet
      portal
      hideMobileTitle
      mobileDismiss="none"
    >
      {content}
    </Sheet>
  );
}
