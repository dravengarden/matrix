import { MoreVert } from "@mui/icons-material";
import { Box, IconButton, Menu, MenuItem, Stack, Typography } from "@mui/material";
import { useState } from "react";
import { openAppSettings } from "../appSettings";
import { swallowStrayDisclosureClick } from "../composerStackDisclosure";
import { ReliableListItemButton } from "../ReliableListItemButton";
import type { BrowserRow } from "../sessionTree";
import type { SessionListRowsContext } from "../sessions/SessionListRows";
import { documentNotice } from "../documents/DocumentNotifications";
import { useMachineNames } from "./useMachineNames";
import { tokenVar } from "../ui/themes/variables";
import {
  UI_FONT_FAMILY,
  UI_ICON,
  UI_RADIUS,
  UI_TYPE,
  UI_WEIGHT,
  uiSize,
} from "../ui/tokens/designTokens";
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
      sx={{
        position: "absolute",
        right: uiSize(4),
        top: uiSize(3),
        display: "flex",
        alignItems: "center",
      }}
    >
      <IconButton
        disableRipple
        className="matrix-session-actions"
        data-menu-open={menu ? "true" : undefined}
        aria-label={`Actions for ${browser.label}`}
        disabled={browser.deleting}
        sx={{
          width: uiSize(22),
          height: uiSize(22),
          p: 0,
          borderRadius: `${UI_RADIUS.inset}px`,
          color: tokenVar("text.secondary"),
          "&:hover": {
            bgcolor: tokenVar("element.selected"),
            color: tokenVar("text.primary"),
          },
        }}
        onClick={(event) => setMenu(event.currentTarget)}
      >
        <MoreVert sx={{ fontSize: UI_ICON.sm }} />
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

function browserMetaChipSx(tone: "success" | "warning" | "neutral") {
  const bg =
    tone === "success"
      ? "status.success.bg"
      : tone === "warning"
        ? "status.warning.bg"
        : "status.neutral.bg";
  const fg =
    tone === "success"
      ? "status.success.fg"
      : tone === "warning"
        ? "status.warning.fg"
        : "text.secondary";
  return {
    display: "inline-block",
    flex: "0 1 auto",
    maxWidth: "100%",
    height: uiSize(16),
    px: uiSize(4),
    borderRadius: `${UI_RADIUS.tail}px`,
    bgcolor: tokenVar(bg),
    color: tokenVar(fg),
    fontFamily: UI_FONT_FAMILY.mono,
    fontSize: UI_TYPE.xs,
    fontWeight: UI_WEIGHT.strong,
    lineHeight: uiSize(16),
    whiteSpace: "nowrap",
    minWidth: 0,
    overflow: "hidden",
    textOverflow: "ellipsis",
  } as const;
}

function DesktopBrowserRow({
  row,
  ctx,
  keyId,
  selected,
  info,
}: Props & {
  keyId: string;
  selected: boolean;
  info: ReturnType<typeof browserDetails>;
}): React.JSX.Element {
  const { browser } = row;
  const { statusMeta, membersSummary, tone, pin, guarded, details } = info;
  return (
    <ReliableListItemButton
      disableRipple
      data-desktop-item={keyId}
      data-workspace-kind="browser"
      data-desktop-current={selected ? "true" : undefined}
      selected={selected}
      disabled={browser.deleting}
      title={details}
      ref={row.folder ? ctx.sortable.registerItem(keyId) : undefined}
      style={row.folder ? ctx.sortable.itemStyle(keyId) : undefined}
      onActivate={() => ctx.onPick(keyId)}
      sx={{
        ...ctx.styles.flushRowSx,
        ...ctx.styles.treeGuideSx(row.depth),
        ...ctx.styles.rowIndentSx(row.depth),
        position: "relative",
        minHeight: uiSize(30),
        py: uiSize(4),
        pr: ctx.styles.ROW_END_PR,
        alignItems: "flex-start",
        "&:hover .matrix-browser-policies, &:focus-within .matrix-browser-policies": {
          opacity: 0,
          pointerEvents: "none",
        },
        "&:has([data-menu-open='true']) .matrix-browser-policies": {
          opacity: 0,
          pointerEvents: "none",
        },
      }}
    >
      <Stack
        sx={{
          flex: 1,
          minWidth: 0,
          justifyContent: "center",
          gap: uiSize(2),
          containerType: "inline-size",
        }}
      >
        <Box
          sx={{
            display: "flex",
            alignItems: "center",
            minWidth: 0,
            gap: uiSize(5),
            minHeight: uiSize(18),
          }}
        >
          <BrowserIcon browser={browser} compact />
          <Typography
            noWrap
            sx={{
              flex: 1,
              minWidth: 0,
              fontSize: UI_TYPE.base,
              fontWeight: selected ? UI_WEIGHT.strong : UI_WEIGHT.medium,
              lineHeight: 1.3,
              color:
                !browser.running && !browser.machines.length
                  ? tokenVar("text.secondary")
                  : tokenVar("text.primary"),
            }}
          >
            {browser.label}
          </Typography>
          <BrowserPolicies pin={pin} guarded={guarded} />
        </Box>
        <Box
          sx={{
            display: "flex",
            alignItems: "center",
            minWidth: 0,
            height: uiSize(16),
            gap: uiSize(2),
          }}
        >
          <Box component="span" sx={browserMetaChipSx(tone)}>
            {statusMeta}
          </Box>
          {membersSummary && (
            <Typography
              component="span"
              noWrap
              sx={{
                flex: "1 1 auto",
                minWidth: 0,
                fontSize: UI_TYPE.xs,
                lineHeight: uiSize(16),
                color: tokenVar("text.muted"),
              }}
            >
              <Box component="span" aria-hidden sx={{ opacity: 0.45 }}>
                {" · "}
              </Box>
              {membersSummary}
            </Typography>
          )}
        </Box>
      </Stack>
      <BrowserActions row={row} ctx={ctx} />
    </ReliableListItemButton>
  );
}

export function SidebarBrowserRow({ row, ctx }: Props): React.JSX.Element {
  const { browser } = row;
  const key = browserKey(browser.browser_id);
  const selected = ctx.activeId === key;
  const machines = useMachineNames();
  const info = browserDetails(browser, machines);
  if (ctx.desktop) {
    return <DesktopBrowserRow row={row} ctx={ctx} keyId={key} selected={selected} info={info} />;
  }
  const { subtitle, pin, guarded } = info;
  return (
    <ReliableListItemButton
      data-desktop-item={key}
      data-workspace-kind="browser"
      data-desktop-current={selected ? "true" : undefined}
      selected={selected}
      disabled={browser.deleting}
      ref={row.folder ? ctx.sortable.registerItem(key) : undefined}
      style={row.folder ? ctx.sortable.itemStyle(key) : undefined}
      beforeTouchActivate={swallowStrayDisclosureClick}
      onActivate={() => ctx.onPick(key)}
      sx={{
        ...ctx.styles.flushRowSx,
        ...ctx.styles.treeGuideSx(row.depth),
        ...ctx.styles.rowIndentSx(row.depth),
        minHeight: 44,
        py: uiSize(4),
        gap: 0,
        pr: ctx.styles.ROW_END_PR,
      }}
    >
      <TouchRowLead>
        <BrowserIcon browser={browser} />
      </TouchRowLead>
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
        </Box>
        <Typography component="div" variant="caption" noWrap color="text.secondary">
          {subtitle}
        </Typography>
      </Box>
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
    </ReliableListItemButton>
  );
}
