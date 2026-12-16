import { DescriptionOutlined, DragIndicator, MoreVert } from "@mui/icons-material";
import { Box, IconButton, ListItemText } from "@mui/material";
import { ReliableListItemButton } from "../ReliableListItemButton";
import { pinnedDocKey } from "../pinnedDocs/model";
import { requestPinnedDocActions } from "../pinnedDocs/sidebarActions";
import type { PinnedDocRow } from "../sessionTree";
import type { SessionListRowsContext } from "./SessionListRows";
import { uiSize } from "../ui";

export function SidebarPinnedDocRow({
  row,
  ctx,
}: {
  row: PinnedDocRow;
  ctx: SessionListRowsContext;
}) {
  const key = pinnedDocKey(row.doc.id);
  const selected = ctx.activeId === key;
  return (
    <ReliableListItemButton
      data-desktop-item={key}
      data-workspace-kind="pinned_doc"
      data-desktop-current={selected ? "true" : undefined}
      selected={selected}
      ref={ctx.sortable.registerItem(key)}
      style={ctx.sortable.itemStyle(key)}
      onActivate={() => ctx.onPick(key)}
      sx={{
        ...ctx.styles.flushRowSx,
        ...ctx.styles.treeGuideSx(row.depth),
        ...ctx.styles.rowIndentSx(row.depth),
        ...ctx.styles.dropHighlightSx(ctx.dropHighlight(row, key)),
        minHeight: ctx.desktop ? uiSize(30) : 44,
        py: uiSize(4),
        gap: uiSize(4),
        pr: ctx.desktop ? uiSize(6) : 0,
      }}
    >
      <IconButton
        className="matrix-session-grip"
        aria-label={`Drag ${row.doc.title}`}
        {...ctx.sortable.handleProps(key)}
        sx={{
          color: "text.disabled",
          p: ctx.desktop ? 0 : undefined,
          width: ctx.desktop ? uiSize(18) : 44,
          height: ctx.desktop ? uiSize(24) : 44,
        }}
      >
        <DragIndicator fontSize="small" />
      </IconButton>
      <DescriptionOutlined fontSize="small" color="action" />
      <ListItemText
        primary={row.doc.title}
        secondary={row.doc.source_kind === "vasco_spec" ? "Spec" : "Pinned document"}
        slotProps={{
          primary: { noWrap: true },
          secondary: { noWrap: true, sx: { fontSize: "0.75rem" } },
        }}
      />
      <Box onPointerDown={(event) => event.stopPropagation()}>
        <IconButton
          className="matrix-session-actions"
          aria-label={`Actions for ${row.doc.title}`}
          sx={{
            width: ctx.desktop ? uiSize(24) : 44,
            height: ctx.desktop ? uiSize(24) : 44,
            p: ctx.desktop ? 0 : undefined,
          }}
          onClick={(event) => {
            event.stopPropagation();
            requestPinnedDocActions(row.doc.id);
          }}
        >
          <MoreVert fontSize="small" />
        </IconButton>
      </Box>
    </ReliableListItemButton>
  );
}
