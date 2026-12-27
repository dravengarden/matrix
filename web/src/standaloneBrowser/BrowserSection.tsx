import { ServiceGate } from "../service/ServiceGate";
import { BROWSER_SECTION_KEY } from "../sessionTree";
import { Add, ExpandMore, ChevronRight, WebAssetOutlined } from "@mui/icons-material";
import { Box, IconButton, Typography } from "@mui/material";
import { useState } from "react";
import { ReliableListItemButton } from "../ReliableListItemButton";
import type { BrowserSectionRow, SidebarBrowser } from "../sessionTree";
import type { SessionListRowsContext } from "../sessions/SessionListRows";
import { tokenVar } from "../ui/themes/variables";
import {
  UI_BORDER,
  UI_FONT_FAMILY,
  UI_ICON,
  UI_RADIUS,
  UI_TYPE,
  UI_WEIGHT,
  uiSize,
} from "../ui/tokens/designTokens";
import { browserGroups } from "./sidebar";
import { TouchRowLead } from "./BrowserIdentity";
import { SidebarBrowserRow } from "./SidebarBrowserRow";
import { CREATE_BROWSER_REQUEST } from "./CreateBrowserFields";

function BrowserSectionCount({
  desktop,
  running,
  total,
}: {
  desktop: boolean;
  running: number;
  total: number;
}) {
  if (!desktop) {
    return (
      <Typography
        variant="caption"
        color={running ? "success.main" : "text.secondary"}
        sx={{ ml: 0.75, fontVariantNumeric: "tabular-nums" }}
      >
        {running ? `${running} running` : total}
      </Typography>
    );
  }
  return (
    <Typography
      sx={{
        display: "inline-flex",
        alignItems: "center",
        gap: uiSize(3),
        height: uiSize(16),
        px: uiSize(5),
        ml: uiSize(2),
        borderRadius: `${UI_RADIUS.tail}px`,
        bgcolor: tokenVar(running ? "status.success.bg" : "status.neutral.bg"),
        color: tokenVar(running ? "status.success.fg" : "text.muted"),
        fontFamily: UI_FONT_FAMILY.mono,
        fontSize: UI_TYPE.xs,
        fontWeight: UI_WEIGHT.strong,
        lineHeight: uiSize(16),
        fontVariantNumeric: "tabular-nums",
      }}
    >
      {running > 0 && (
        <Box
          component="span"
          aria-hidden
          sx={{
            width: uiSize(5),
            height: uiSize(5),
            borderRadius: "50%",
            bgcolor: tokenVar("status.success.solid"),
            flexShrink: 0,
          }}
        />
      )}
      {running ? `${running} running` : total}
    </Typography>
  );
}

function BrowserSectionHeader({
  collapsed,
  running,
  total,
  create,
  sx,
  desktop,
  onToggle,
}: {
  collapsed: boolean;
  running: number;
  total: number;
  create: ((folder: string | null) => void) | false | undefined;
  sx: Record<string, unknown>;
  desktop: boolean;
  onToggle: () => void;
}) {
  const Chevron = collapsed ? ChevronRight : ExpandMore;
  return (
    <Box sx={{ display: "flex", alignItems: "center", gap: desktop ? uiSize(2) : 0 }}>
      <ReliableListItemButton
        disableRipple={desktop}
        aria-expanded={!collapsed}
        onActivate={onToggle}
        sx={{ ...sx, flex: 1, minWidth: 0 }}
      >
        {desktop ? (
          <Chevron
            sx={{
              fontSize: UI_ICON.sm,
              width: UI_ICON.sm,
              height: UI_ICON.sm,
              color: tokenVar("text.muted"),
              flexShrink: 0,
            }}
          />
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
        <Typography
          variant={desktop ? undefined : "body2"}
          sx={
            desktop
              ? {
                  fontSize: UI_TYPE.md,
                  fontWeight: UI_WEIGHT.strong,
                  color: tokenVar("text.secondary"),
                  letterSpacing: "0.01em",
                  lineHeight: 1.2,
                }
              : { fontWeight: 600 }
          }
        >
          Browsers
        </Typography>
        <BrowserSectionCount desktop={desktop} running={running} total={total} />
      </ReliableListItemButton>
      {create && (
        <IconButton
          disableRipple
          size="small"
          aria-label="New Browser"
          title="New Browser"
          onClick={() => {
            globalThis.dispatchEvent(new Event(CREATE_BROWSER_REQUEST));
            create(null);
          }}
          sx={{
            width: uiSize(24),
            height: uiSize(24),
            p: 0,
            flexShrink: 0,
            borderRadius: `${UI_RADIUS.inset}px`,
            color: tokenVar("text.secondary"),
            "&:hover": {
              bgcolor: tokenVar("element.hover"),
              color: tokenVar("text.primary"),
            },
          }}
        >
          <Add sx={{ fontSize: UI_ICON.sm }} />
        </IconButton>
      )}
    </Box>
  );
}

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
    ? {
        ...ctx.styles.flushRowSx,
        minHeight: uiSize(26),
        height: uiSize(26),
        py: 0,
        gap: uiSize(4),
        px: uiSize(6),
      }
    : {
        ...ctx.styles.rowIndentSx(0),
        minHeight: 44,
        pr: ctx.styles.ROW_END_PR,
      };
  const MoreChevron = more ? ExpandMore : ChevronRight;
  return (
    <Box
      component="li"
      ref={ctx.sortable.registerItem(BROWSER_SECTION_KEY)}
      style={ctx.sortable.itemStyle(BROWSER_SECTION_KEY)}
      sx={{
        listStyle: "none",
        ...(ctx.desktop
          ? { mt: uiSize(8), pt: uiSize(6), borderTop: UI_BORDER.subtle }
          : { mt: 0.5, borderTop: 1, borderColor: "divider" }),
      }}
    >
      <ServiceGate fn="page.browsers">
      <BrowserSectionHeader
        collapsed={collapsed}
        running={running}
        total={row.browsers.length}
        create={create}
        sx={sx}
        desktop={ctx.desktop}
        onToggle={toggle}
      />
      </ServiceGate>
      {!collapsed && (
        <Box
          sx={
            ctx.desktop
              ? { display: "flex", flexDirection: "column", gap: uiSize(1), mt: uiSize(2) }
              : undefined
          }
        >
          {primary.map(item)}
          {other.length > 0 && (
            <ReliableListItemButton
              disableRipple={ctx.desktop}
              aria-expanded={more}
              onActivate={() => setMore(!more)}
              sx={{
                ...sx,
                ...(ctx.desktop
                  ? {
                      minHeight: uiSize(24),
                      height: uiSize(24),
                      pl: uiSize(10),
                      color: tokenVar("text.muted"),
                      "&:hover": {
                        bgcolor: tokenVar("element.hover"),
                        color: tokenVar("text.secondary"),
                      },
                    }
                  : { color: "text.secondary" }),
              }}
            >
              {ctx.desktop ? (
                <MoreChevron sx={{ fontSize: UI_ICON.xs, flexShrink: 0 }} />
              ) : (
                <TouchRowLead>
                  <MoreChevron fontSize="small" />
                </TouchRowLead>
              )}
              <Typography
                variant={ctx.desktop ? undefined : "body2"}
                sx={
                  ctx.desktop
                    ? { fontSize: UI_TYPE.sm, fontWeight: UI_WEIGHT.medium, lineHeight: 1.2 }
                    : undefined
                }
              >
                Other accounts ({other.length})
              </Typography>
            </ReliableListItemButton>
          )}
          {more && other.map(item)}
        </Box>
      )}
    </Box>
  );
}
