import { Box } from "@mui/material";
import { useState } from "react";
import { buildSessionListSx } from "../SessionList";
import { SessionTrashSection } from "../SessionTrash";
import type { SidebarBrowser } from "../sessionTree";
import type { SessionListRowsContext } from "../sessions/SessionListRows";
import { buildSessionListRowStyles } from "../sessions/sessionListRowStyles";
import { SurfaceScope } from "../surface/SurfaceProfile";
import { BrowserSection } from "./BrowserSection";

export default { title: "Browsers/Sidebar", parameters: { layout: "fullscreen" } };

const account = (accountId: string, label: string, provider: string) => ({
  id: accountId,
  label,
  provider,
  browser_enabled: true,
});
const sidebarBrowser = (
  origin: SidebarBrowser["origin"],
  label: string,
  accounts: SidebarBrowser["accounts"],
  facts: Partial<SidebarBrowser> = {},
): SidebarBrowser => ({
  origin,
  id: label,
  browser_id: `${origin}/${label}`,
  label,
  accounts,
  machines: [{ machine_id: "ovh", guarded: false }],
  pinned: false,
  pinned_machine: null,
  pinned_guarded: false,
  state: null,
  folder_id: null,
  running: false,
  deleting: false,
  ...facts,
});
const pinned = { pinned: true, pinned_machine: "ovh" };
const sidebarBrowserRows = [
  sidebarBrowser("account", "Claude · Lark", [account("lark", "Lark", "claude-code")], {
    ...pinned,
    running: true,
    state: "attached",
  }),
  sidebarBrowser("account", "DeepSeek · Mole", [account("mole", "Mole", "claude-deepseek")]),
  sidebarBrowser(
    "shared",
    "Heron",
    [account("fox", "Grok · Fox", "grok"), account("pika", "OpenAI · Pika, Husky", "codex")],
    { ...pinned, pinned_guarded: true },
  ),
  sidebarBrowser("account", "Claude · Otter", [account("otter", "Otter", "claude-code")], {
    machines: [],
  }),
];
const noop = () => {};

function MobileSidebar() {
  const [collapsed, setCollapsed] = useState(false);
  const styles = buildSessionListRowStyles(false, true);
  const ctx = {
    desktop: false,
    styles,
    activeId: null,
    onPick: noop,
    setFolderCollapsed: (_ids: readonly string[], value: boolean) => setCollapsed(value),
    sortable: { registerItem: () => noop, itemStyle: () => ({}) },
  } as unknown as SessionListRowsContext;
  return (
    <Box
      sx={{
        ...buildSessionListSx({
          desktop: false,
          mobileDrawer: true,
          pinned: false,
          movePicking: false,
          movePick: null,
        }),
        width: 358,
        maxWidth: "100%",
        height: "100dvh",
        boxSizing: "border-box",
        bgcolor: "background.default",
      }}
    >
      <BrowserSection
        ctx={ctx}
        row={{
          kind: "browser",
          folder: null,
          depth: 0,
          browsers: sidebarBrowserRows,
          creatable: false,
          collapsed,
        }}
      />
      <SessionTrashSection
        tree={{ entries: 90, rows: [], sessions: [], folders: [], drafts: [], soonest: null }}
        expanded={new Set()}
        onToggle={noop}
        retentionDays={30}
        now={0}
        desktop={false}
        rowSx={styles.trashRowSx}
        onOpenRow={noop}
        onOpenMenu={noop}
      />
    </Box>
  );
}

function DesktopSidebar() {
  const [collapsed, setCollapsed] = useState(false);
  const [activeId, setActiveId] = useState<string | null>("browser:account/Claude · Lark");
  const styles = buildSessionListRowStyles(true, false);
  const ctx = {
    desktop: true,
    styles,
    activeId,
    allowNewSession: true,
    onNewInFolder: noop,
    onPick: (id: string) => setActiveId(id),
    setFolderCollapsed: (_ids: readonly string[], value: boolean) => setCollapsed(value),
    sortable: { registerItem: () => noop, itemStyle: () => ({}) },
  } as unknown as SessionListRowsContext;
  return (
    <Box
      component="ul"
      sx={{
        ...buildSessionListSx({
          desktop: true,
          mobileDrawer: false,
          pinned: false,
          movePicking: false,
          movePick: null,
        }),
        m: 0,
        listStyle: "none",
        width: 248,
        height: "100dvh",
        boxSizing: "border-box",
        bgcolor: "var(--cb-surface-subtle, background.default)",
      }}
    >
      <BrowserSection
        ctx={ctx}
        row={{
          kind: "browser",
          folder: null,
          depth: 0,
          browsers: sidebarBrowserRows,
          creatable: true,
          collapsed,
        }}
      />
    </Box>
  );
}

/** Compact Desktop sidebar rail section matching session rows' density and micro-chips. */
export const DesktopSidebarSection = {
  render: () => (
    <SurfaceScope
      profile={{
        kind: "desktop",
        input: "keyboard-pointer",
        touchCapable: false,
        finePointer: true,
        hover: true,
      }}
    >
      <DesktopSidebar />
    </SurfaceScope>
  ),
};

/** Browser rows share the Trash and Triggers header columns on touch. */
export const MobileSidebarSection = {
  parameters: {
    appleDevice: {
      defaults: { device: "iphone-18-pro", orientation: "portrait" },
    },
  },
  render: () => (
    <SurfaceScope
      profile={{
        kind: "mobile",
        input: "touch",
        touchCapable: true,
        finePointer: false,
        hover: false,
      }}
    >
      <MobileSidebar />
    </SurfaceScope>
  ),
};
