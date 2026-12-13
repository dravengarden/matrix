/** A standalone Machine browser (chg-9c8gx3) in the Sessions tree: a globe,
 * its name and a muted state. Activating it opens the browser as a workspace
 * item. Desktop also offers clear and delete, each with confirmation. */
import { MoreVert, PublicOutlined } from "@mui/icons-material";
import { Box, IconButton, ListItemText, Menu, MenuItem } from "@mui/material";
import { useState } from "react";
import { swallowStrayDisclosureClick } from "../composerStackDisclosure";
import { ReliableListItemButton } from "../ReliableListItemButton";
import type { BrowserRow } from "../sessionTree";
import type { SessionListRowsContext } from "../sessions/SessionListRows";
import { documentNotice } from "../documents/DocumentNotifications";
import { uiSize } from "../ui";
import { clearBrowserData, deleteBrowser } from "./api";
import { browserKey, leaveBrowserWorkspace } from "./route";
import { refreshBrowsersSoon, useStandaloneBrowsers } from "./store";

type Pending = "clear" | "delete" | null;

export function SidebarBrowserRow({
  row,
  ctx,
}: {
  row: BrowserRow;
  ctx: SessionListRowsContext;
}): React.JSX.Element {
  const key = browserKey(row.browser.browser_id);
  const selected = ctx.activeId === key;
  const [menu, setMenu] = useState<HTMLElement | null>(null);
  const [pending, setPending] = useState<Pending>(null);
  const browsers = useStandaloneBrowsers();
  const record =
    browsers.status === "ready"
      ? browsers.list.browsers.find((item) => item.browser_id === row.browser.browser_id)
      : undefined;
  const state = row.browser.deleting
    ? "Deleting…"
    : row.browser.running
      ? `Running · ${row.browser.machine_id}`
      : row.browser.machine_id;
  const close = () => {
    setMenu(null);
    setPending(null);
  };
  const run = (action: "clear" | "delete") => {
    if (pending !== action) {
      setPending(action);
      return;
    }
    close();
    if (!record) return;
    const request = action === "clear" ? clearBrowserData(record) : deleteBrowser(record);
    if (action === "delete" && selected) leaveBrowserWorkspace();
    request.finally(refreshBrowsersSoon).catch((error: Error) => documentNotice(error.message));
  };
  return (
    <ReliableListItemButton
      data-desktop-item={key}
      data-workspace-kind="browser"
      data-desktop-current={selected ? "true" : undefined}
      selected={selected}
      ref={ctx.sortable.registerItem(key)}
      style={ctx.sortable.itemStyle(key)}
      // The drawer moves on pointerup. Its paired click could dismiss the new sheet.
      beforeTouchActivate={ctx.desktop ? undefined : swallowStrayDisclosureClick}
      onActivate={() => ctx.onPick(key)}
      sx={{
        ...ctx.styles.flushRowSx,
        ...ctx.styles.treeGuideSx(row.depth),
        ...ctx.styles.rowIndentSx(row.depth),
        minHeight: ctx.desktop ? uiSize(30) : 44,
        py: uiSize(4),
        gap: uiSize(4),
        pl: ctx.desktop ? uiSize(22) : undefined,
        pr: ctx.desktop ? uiSize(6) : 0,
        opacity: row.browser.deleting ? 0.6 : 1,
      }}
    >
      <PublicOutlined fontSize="small" color="action" />
      <ListItemText
        primary={row.browser.label}
        secondary={state}
        title={state}
        slotProps={{
          primary: { noWrap: true },
          secondary: { noWrap: true, sx: { fontSize: "0.75rem" } },
        }}
      />
      {ctx.desktop && row.browser.browser_id.startsWith("brw-") && (
        <Box onPointerDown={(event) => event.stopPropagation()}>
          <IconButton
            className="cowboy-session-actions"
            aria-label={`Actions for ${row.browser.label}`}
            disabled={row.browser.deleting}
            sx={{
              width: uiSize(24),
              height: uiSize(24),
              p: 0,
            }}
            onClick={(event) => {
              event.stopPropagation();
              setMenu(event.currentTarget);
            }}
          >
            <MoreVert fontSize="small" />
          </IconButton>
          <Menu anchorEl={menu} open={menu !== null} onClose={close}>
            <MenuItem onClick={() => run("clear")}>
              {pending === "clear" ? "Confirm: clear cookies and site data" : "Clear data…"}
            </MenuItem>
            <MenuItem onClick={() => run("delete")} sx={{ color: "error.main" }}>
              {pending === "delete" ? "Confirm: delete this browser" : "Delete…"}
            </MenuItem>
          </Menu>
        </Box>
      )}
    </ReliableListItemButton>
  );
}
