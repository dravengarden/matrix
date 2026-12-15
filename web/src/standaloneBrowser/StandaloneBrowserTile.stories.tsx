import { Box } from "@mui/material";
import { useState } from "react";
import { chromeState } from "../machineBrowser/browserChrome";
import { type BrowserModel, INITIAL_BROWSER_MODEL } from "../machineBrowser/browserModel";
import { DesktopBrowserModal } from "../machineBrowser/DesktopBrowserModal";
import { BrowserFrame } from "../machineBrowser/MachineBrowserFrame";
import { browserCommands, browserMenuItems } from "../machineBrowser/MachineBrowserSheet";
import { newEntryLatch } from "../machineBrowser/shareRules";
import { BrowserMemberPicker } from "./AccountBrowserTile";
import { pinnedLabel } from "./destination";

export default { title: "Browsers/Stage" };
const noop = () => {};
const account = { id: "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee", label: "Finch" };
export function AccountOrigin() {
  const [opening, setOpening] = useState(false);
  const machineLabel = pinnedLabel("alpha");
  const model: BrowserModel = {
    ...INITIAL_BROWSER_MODEL,
    loaded: true,
    ...(opening ? { busy: "open" as const } : {}),
    read: {
      machine_id: null,
      placements: [],
      state: null,
      admission: null,
      pinned: true,
      pinned_machine: "alpha",
      choose_machine: true,
      browser_identity: "own",
    },
  };
  const browser = {
    model,
    dispatch: noop,
    refresh: noop,
    open: () => setOpening(true),
    reset: noop,
    snapshot: noop,
    navigate: noop,
    hibernate: noop,
    restart: noop,
  };
  const areaRef = { current: null };
  return (
    <Box sx={{ display: "flex", height: 480 }}>
      <DesktopBrowserModal
        open
        embedded
        onClose={noop}
        identity={{
          accountLabel: account.label,
          machineLabel,
          status: opening ? "Opening" : "Ready",
          shared: false,
        }}
        chrome={chromeState(model, false, 1)}
        onChord={noop}
        menu={null}
      >
        <BrowserFrame
          areaRef={areaRef}
          browser={browser}
          account={account}
          machineLabel={machineLabel}
          touch={false}
          link={false}
          pinned={!!model.read?.pinned}
          retry={false}
          commands={browserCommands(browser, areaRef, false, undefined, newEntryLatch())}
          enabling={false}
          onEnableBrowser={undefined}
          onConfirm={noop}
          onControls={noop}
          onKeyboard={noop}
        />
      </DesktopBrowserModal>
    </Box>
  );
}

export function SharedOrigin() {
  return (
    <BrowserMemberPicker
      select={noop}
      row={{
        id: "aaaaaaaa-bbbb-4ccc-8ddd-ffffffffffff",
        origin: "shared",
        label: "Research",
        machines: [{ machine_id: "beta", guarded: true }],
        state: null,
        pinned: false,
        pinned_machine: null,
        deleting: false,
        accounts: [
          { ...account, provider: "codex", browser_enabled: true },
          {
            id: "11111111-2222-4333-8444-555555555555",
            provider: "grok",
            label: "Fox",
            browser_enabled: false,
          },
        ],
      }}
    />
  );
}

function AttachedToolbar({ width }: { width: number }) {
  const [action, setAction] = useState("");
  const model: BrowserModel = {
    ...INITIAL_BROWSER_MODEL,
    viewer: {
      target: {
        machine_id: "alpha",
        instance: { account_id: account.id, instance_id: "b-1", incarnation: 1 },
      },
      generation: 1,
      takeover: false,
    },
  };
  const chrome = { ...chromeState(model, true, 1), hibernate: true, snapshot: true };
  const items = browserMenuItems({
    model,
    chrome,
    commands: {
      open: noop,
      attach: noop,
      detach: () => setAction("Stop viewing"),
      snapshot: () => setAction("Save snapshot"),
      refresh: () => setAction("Refresh state"),
      reset: noop,
      restart: noop,
      hibernate: noop,
      dismiss: noop,
      notice: noop,
    },
    ask: setAction,
    onPaste: () => setAction("Paste"),
    onClipboard: () => setAction("Remote clipboard"),
    onClose: () => setAction("Close"),
  });
  return (
    <Box sx={{ width, display: "flex", height: 360 }}>
      <DesktopBrowserModal
        embedded
        open
        onClose={noop}
        identity={{
          accountLabel: "DeepSeek · Mole",
          machineLabel: "OVH Matrix",
          status: "Attached",
          shared: false,
        }}
        chrome={chrome}
        onChord={setAction}
        items={items}
      >
        <Box role="status">{action}</Box>
      </DesktopBrowserModal>
    </Box>
  );
}

export function WideToolbar() {
  return <AttachedToolbar width={960} />;
}

export function NarrowToolbar() {
  return <AttachedToolbar width={360} />;
}
