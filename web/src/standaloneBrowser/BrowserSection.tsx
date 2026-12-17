import { BROWSER_SECTION_KEY } from "../sessionTree";
import { Add, ExpandMore, ChevronRight, WebAssetOutlined } from "@mui/icons-material";
import { Box, IconButton, Typography } from "@mui/material";
import { useState } from "react";
import { ReliableListItemButton } from "../ReliableListItemButton";
import type { BrowserSectionRow, SidebarBrowser } from "../sessionTree";
import type { SessionListRowsContext } from "../sessions/SessionListRows";
import { browserGroups } from "./sidebar";
import { TouchRowLead } from "./BrowserIdentity";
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
  const sx = ctx.desktop
    ? { ...ctx.styles.flushRowSx, minHeight: 32, gap: 0.75, px: 1 }
    : {
        ...ctx.styles.rowIndentSx(0),
        minHeight: 44,
        pr: ctx.styles.ROW_END_PR,
      };
  const Chevron = collapsed ? ChevronRight : ExpandMore;
  const MoreChevron = more ? ExpandMore : ChevronRight;
  return (
    <Box
      component="li"
      ref={ctx.sortable.registerItem(BROWSER_SECTION_KEY)}
      style={ctx.sortable.itemStyle(BROWSER_SECTION_KEY)}
      sx={{
        listStyle: "none",
        ...(ctx.desktop ? { mt: 1, pt: 0.5 } : { mt: 0.5 }),
        borderTop: 1,
        borderColor: "divider",
      }}
    >
      <Box sx={{ display: "flex", alignItems: "center" }}>
        <ReliableListItemButton aria-expanded={!collapsed} onActivate={toggle} sx={sx}>
          {ctx.desktop ? (
            <Chevron fontSize="small" />
          ) : (
            <>
              <Box
                className="matrix-session-grip matrix-folder-chevron"
                aria-hidden
                sx={{
                  width: 44,
                  height: 44,
                  flexShrink: 0,
                  display: "grid",
                  placeItems: "center",
                  color: "text.secondary",
                }}
              >
                <Chevron sx={{ fontSize: "1.5rem" }} />
              </Box>
              <WebAssetOutlined
                fontSize="medium"
                sx={{ mr: 0.75, flexShrink: 0, color: "text.secondary" }}
              />
            </>
          )}
          <Typography variant="body2" fontWeight={600}>
            Browsers
          </Typography>
          <Typography
            variant="caption"
            color={running ? "success.main" : "text.secondary"}
            sx={{
              ml: ctx.desktop ? 0 : 0.75,
              fontVariantNumeric: "tabular-nums",
            }}
          >
            {running ? `${running} running` : row.browsers.length}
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
              sx={{
                ...sx,
                ...(ctx.desktop && { pl: 2 }),
                color: "text.secondary",
              }}
            >
              {ctx.desktop ? (
                <MoreChevron fontSize="small" />
              ) : (
                <TouchRowLead>
                  <MoreChevron fontSize="small" />
                </TouchRowLead>
              )}
              <Typography variant="body2">Other accounts ({other.length})</Typography>
            </ReliableListItemButton>
          )}
          {more && other.map(item)}
        </>
      )}
    </Box>
  );
}
