import { BROWSER_SECTION_KEY } from "../sessionTree";
import { Add, ExpandMore, ChevronRight } from "@mui/icons-material";
import { Box, IconButton, Typography } from "@mui/material";
import { useState } from "react";
import { ReliableListItemButton } from "../ReliableListItemButton";
import type { BrowserSectionRow, SidebarBrowser } from "../sessionTree";
import type { SessionListRowsContext } from "../sessions/SessionListRows";
import { browserGroups } from "./sidebar";
import { SidebarBrowserRow } from "./SidebarBrowserRow";
import { CREATE_BROWSER_REQUEST } from "./CreateBrowserFields";

export function BrowserSection({
  row,
  ctx,
}: {
  row: BrowserSectionRow;
  ctx: SessionListRowsContext;
}) {
  const { collapsed } = row;
  const [more, setMore] = useState(false);
  const { primary, other, running } = browserGroups(row.browsers);
  const toggle = () => ctx.setFolderCollapsed([BROWSER_SECTION_KEY], !collapsed);
  const create = ctx.desktop && row.creatable && ctx.allowNewSession && ctx.onNewInFolder;
  if (!create && !row.browsers.length) return null;
  const item = (browser: SidebarBrowser) => (
    <SidebarBrowserRow
      key={browser.browser_id}
      row={{ kind: "browser", browser, folder: null, depth: 0 }}
      ctx={ctx}
    />
  );
  const sx = { ...ctx.styles.flushRowSx, minHeight: ctx.desktop ? 32 : 44, gap: 0.75, px: 1 };
  return (
    <Box
      component="li"
      ref={ctx.sortable.registerItem(BROWSER_SECTION_KEY)}
      style={ctx.sortable.itemStyle(BROWSER_SECTION_KEY)}
      sx={{ listStyle: "none", mt: 1, pt: 0.5, borderTop: 1, borderColor: "divider" }}
    >
      <Box sx={{ display: "flex", alignItems: "center" }}>
        <ReliableListItemButton aria-expanded={!collapsed} onActivate={toggle} sx={sx}>
          {collapsed ? <ChevronRight fontSize="small" /> : <ExpandMore fontSize="small" />}
          <Typography variant="body2" fontWeight={600}>
            Browsers
          </Typography>
          <Typography variant="caption" color={running ? "success.main" : "text.secondary"}>
            {running} running
          </Typography>
        </ReliableListItemButton>
        {create && (
          <IconButton
            size="small"
            aria-label="New Browser"
            title="New Browser"
            onClick={() => {
              globalThis.dispatchEvent(new Event(CREATE_BROWSER_REQUEST));
              create(null);
            }}
          >
            <Add fontSize="small" />
          </IconButton>
        )}
      </Box>
      {!collapsed && (
        <>
          {primary.map(item)}
          {other.length > 0 && (
            <ReliableListItemButton
              aria-expanded={more}
              onActivate={() => setMore(!more)}
              sx={{ ...sx, pl: 2, color: "text.secondary" }}
            >
              {more ? <ExpandMore fontSize="small" /> : <ChevronRight fontSize="small" />}
              <Typography variant="body2">Other accounts ({other.length})</Typography>
            </ReliableListItemButton>
          )}
          {more && other.map(item)}
        </>
      )}
    </Box>
  );
}
