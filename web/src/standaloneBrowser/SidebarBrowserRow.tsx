import { MoreVert } from "@mui/icons-material";
import { Box, IconButton, Menu, MenuItem, Typography } from "@mui/material";
import { useState } from "react";
import { openAppSettings } from "../appSettings";
import { swallowStrayDisclosureClick } from "../composerStackDisclosure";
import { ReliableListItemButton } from "../ReliableListItemButton";
import type { BrowserRow } from "../sessionTree";
import type { SessionListRowsContext } from "../sessions/SessionListRows";
import { documentNotice } from "../documents/DocumentNotifications";
import { useMachineNames } from "./useMachineNames";
import { uiSize } from "../ui";
import { clearBrowserData, deleteBrowser, hibernateBrowser } from "./api";
import { BrowserIcon, BrowserPolicies, browserDetails, TouchRowLead } from "./BrowserIdentity";
import { browserKey, leaveBrowserWorkspace } from "./route";
import { refreshBrowsersSoon, useStandaloneBrowsers } from "./store";

type Props = { row: BrowserRow; ctx: SessionListRowsContext };

function BrowserActions({ row, ctx }: Props) {
  const { browser } = row;
  const key = browserKey(browser.browser_id);
  const [menu, setMenu] = useState<HTMLElement | null>(null);
  const [pending, setPending] = useState<"clear" | "delete" | null>(null);
  const browsers = useStandaloneBrowsers(false);
  const general = browser.origin === "general" && browser.browser_id.startsWith("brw-");
  const record =
    general && browsers.status === "ready"
      ? browsers.list.browsers.find((item) => item.browser_id === browser.browser_id)
      : undefined;
  const target =
    record?.state && browser.running && record.state.state === browser.state
      ? { machine_id: record.machine_id, instance: record.state.instance }
      : null;
  const close = () => {
    setMenu(null);
    setPending(null);
  };
  const run = (action: "clear" | "delete" | "hibernate") => {
    if (!record) return;
    if (action !== "hibernate" && pending !== action) {
      setPending(action);
      return;
    }
    close();
    const request =
      action === "clear"
        ? clearBrowserData(record)
        : action === "delete"
          ? deleteBrowser(record)
          : target && hibernateBrowser(record.browser_id, target);
    if (!request) return;
    if (action === "delete" && ctx.activeId === key) leaveBrowserWorkspace();
    request.finally(refreshBrowsersSoon).catch((error: Error) => documentNotice(error.message));
  };
  return (
    <Box
      onPointerDown={(event) => event.stopPropagation()}
      onClick={(event) => event.stopPropagation()}
    >
      <IconButton
        className="matrix-session-actions"
        aria-label={`Actions for ${browser.label}`}
        disabled={browser.deleting}
        sx={{ width: uiSize(24), height: uiSize(24), p: 0 }}
        onClick={(event) => setMenu(event.currentTarget)}
      >
        <MoreVert fontSize="small" />
      </IconButton>
      {menu && (
        <Menu anchorEl={menu} open onClose={close}>
          <MenuItem
            onClick={() => {
              close();
              ctx.onPick(key);
            }}
          >
            Open
          </MenuItem>
          {!general && (
            <MenuItem
              onClick={() => {
                close();
                openAppSettings({ tab: "providers" });
              }}
            >
              Manage accounts
            </MenuItem>
          )}
          {target && <MenuItem onClick={() => run("hibernate")}>Hibernate</MenuItem>}
          {general && (
            <MenuItem disabled={!record} onClick={() => run("clear")}>
              {pending === "clear" ? "Confirm: clear cookies and site data" : "Clear data…"}
            </MenuItem>
          )}
          {general && (
            <MenuItem disabled={!record} onClick={() => run("delete")} sx={{ color: "error.main" }}>
              {pending === "delete" ? "Confirm: delete this browser" : "Delete…"}
            </MenuItem>
          )}
        </Menu>
      )}
    </Box>
  );
}

export function SidebarBrowserRow({ row, ctx }: Props): React.JSX.Element {
  const { browser } = row;
  const key = browserKey(browser.browser_id);
  const selected = ctx.activeId === key;
  const machines = useMachineNames();
  const { subtitle, pin, guarded, details } = browserDetails(browser, machines);
  return (
    <ReliableListItemButton
      data-desktop-item={key}
      data-workspace-kind="browser"
      data-desktop-current={selected ? "true" : undefined}
      selected={selected}
      disabled={browser.deleting}
      title={ctx.desktop ? details : undefined}
      ref={row.folder ? ctx.sortable.registerItem(key) : undefined}
      style={row.folder ? ctx.sortable.itemStyle(key) : undefined}
      beforeTouchActivate={ctx.desktop ? undefined : swallowStrayDisclosureClick}
      onActivate={() => ctx.onPick(key)}
      sx={{
        ...ctx.styles.flushRowSx,
        ...ctx.styles.treeGuideSx(row.depth),
        ...ctx.styles.rowIndentSx(row.depth),
        minHeight: 44,
        py: uiSize(4),
        gap: ctx.desktop ? uiSize(8) : 0,
        pr: ctx.styles.ROW_END_PR,
      }}
    >
      {ctx.desktop ? (
        <BrowserIcon browser={browser} />
      ) : (
        <TouchRowLead>
          <BrowserIcon browser={browser} />
        </TouchRowLead>
      )}
      <Box sx={{ flex: 1, minWidth: 0, containerType: "inline-size" }}>
        <Box sx={{ display: "flex", alignItems: "center", gap: 0.5 }}>
          <Typography
            variant="body2"
            noWrap
            sx={{
              flex: 1,
              color:
                !browser.running && !browser.machines.length ? "text.secondary" : "text.primary",
            }}
          >
            {browser.label}
          </Typography>
          {ctx.desktop && <BrowserPolicies pin={pin} guarded={guarded} />}
        </Box>
        <Typography component="div" variant="caption" noWrap color="text.secondary">
          {subtitle}
        </Typography>
      </Box>
      {ctx.desktop ? (
        <BrowserActions row={row} ctx={ctx} />
      ) : (
        <Box
          sx={{
            width: 44,
            flexShrink: 0,
            display: "flex",
            alignItems: "center",
            justifyContent: "center",
            gap: 0.5,
          }}
        >
          <BrowserPolicies pin={pin} guarded={guarded} iconOnly />
        </Box>
      )}
    </ReliableListItemButton>
  );
}
