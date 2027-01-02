import {
  ExpandLessOutlined,
  ExpandMoreOutlined,
  PendingActionsOutlined,
} from "@mui/icons-material";
import { Box } from "@mui/material";
import type React from "react";
import { shortcutKey } from "../desktop/commands/imeShortcut";
import { HintTooltip } from "../HintTooltip";
import {
  Keycap,
  LoadingMark,
  MetricTooltipWidget,
  MicroBadge,
  uiHoverBadge,
  useUiTokens,
} from "../ui";
import { UI_ICON, UI_RADIUS, uiSize } from "../ui/tokens/designTokens";
import { tokenVar } from "../ui/themes/variables";
import { useSyncLive } from "../store/replica";
import type { SessionChildSummary } from "./SessionListChildRows";

export function ChildFoldTooltip({
  summary,
  label,
}: {
  summary: SessionChildSummary;
  label: string;
}) {
  const total = summary.tasks + summary.forks;
  return (
    <MetricTooltipWidget
      title="Toggle sub-sessions"
      primary={total}
      primaryLabel="linked sessions"
      rows={[
        { label: "Running", value: summary.active, tone: "accent", mono: true },
        { label: "Attention", value: summary.attention, tone: "warning", mono: true },
        {
          label: "Idle",
          value: Math.max(0, total - summary.active - summary.attention),
          mono: true,
        },
        { label: "Workers", value: summary.tasks, mono: true },
        { label: "Forks", value: summary.forks, mono: true },
      ]}
      footer={label}
      shortcut="za"
    />
  );
}

function ChildFoldBadges({ summary }: { summary: SessionChildSummary }) {
  const live = useSyncLive(summary.active > 0);
  return (
    <Box
      component="span"
      sx={{
        display: "flex",
        alignItems: "center",
        gap: uiSize(3),
        minWidth: 0,
        flex: "0 1 auto",
        overflowX: "auto",
        overflowY: "hidden",
        scrollbarWidth: "none",
        "&::-webkit-scrollbar": { display: "none" },
      }}
    >
      {summary.active > 0 && (
        <MicroBadge
          id="running"
          label={`${summary.active} linked sessions running`}
          count={summary.active}
          tone="accent"
          icon={
            <Box
              component="span"
              data-session-child-fold-spinner="true"
              sx={{ display: "inline-flex" }}
            >
              <LoadingMark size={10.5} decorative still={!live} />
            </Box>
          }
          tooltip={false}
        />
      )}
      {summary.attention > 0 && (
        <MicroBadge
          id="attention"
          label={`${summary.attention} linked sessions need attention`}
          count={summary.attention}
          tone="warning"
          icon={<PendingActionsOutlined />}
          tooltip={false}
        />
      )}
      {summary.tasks > 0 && (
        <MicroBadge
          id="workers"
          label={`${summary.tasks} linked worker sessions`}
          count={`↳ ${summary.tasks}`}
          tone="neutral"
          tooltip={false}
        />
      )}
      {summary.forks > 0 && (
        <MicroBadge
          id="forks"
          label={`${summary.forks} linked forks`}
          count={`⑂ ${summary.forks}`}
          tone="neutral"
          tooltip={false}
        />
      )}
    </Box>
  );
}

export function DesktopSessionChildFold({
  parentId,
  summary,
  expanded,
  tone,
  label,
  trigger,
}: {
  parentId: string;
  summary: SessionChildSummary;
  expanded: boolean;
  tone: "warning" | "active" | "idle";
  label: string;
  trigger: (event: React.SyntheticEvent) => void;
}) {
  const tokens = useUiTokens();
  return (
    <HintTooltip
      density="card"
      tooltipGroup="list"
      placement="right"
      widget={<ChildFoldTooltip summary={summary} label={label} />}
      describeChild
    >
      <Box
        component="span"
        role="button"
        tabIndex={0}
        data-desktop-claims="Enter Space"
        data-session-child-fold={parentId}
        data-session-child-fold-tone={tone}
        aria-expanded={expanded}
        aria-keyshortcuts="H L Enter Space"
        aria-label={`${label} · ${summary.tasks} workers, ${summary.forks} forks${summary.active ? ` · ${summary.active} running` : ""}${summary.attention ? ` · ${summary.attention} need attention` : ""}`}
        onPointerDown={(event) => event.stopPropagation()}
        onClick={trigger}
        onKeyDown={(event) => {
          const key = shortcutKey(event.nativeEvent);
          if (key === null) {
            event.stopPropagation();
            return;
          }
          if (
            !event.repeat &&
            !event.metaKey &&
            !event.ctrlKey &&
            !event.altKey &&
            (key === "Enter" || key === " ")
          )
            trigger(event);
        }}
        sx={{
          flex: "0 1 auto",
          display: "inline-flex",
          alignItems: "center",
          minWidth: uiSize(18),
          gap: uiSize(2),
          borderRadius: uiSize(4),
          border: "1px solid transparent",
          boxSizing: "border-box",
          ...uiHoverBadge(tokens, { clickable: true }),
          "&:focus-visible": { outline: `1px solid ${tokenVar("border.focusItem")}` },
          "& [data-child-fold-slot]": { display: "none" },
          "[data-desktop-item]:focus-within &": {
            "& [data-child-fold-chevron] > svg": { visibility: "hidden" },
            "& [data-child-fold-slot]": { display: "inline-flex" },
          },
          "[data-desktop-pinned='true'] &": {
            "& [data-child-fold-chevron] > svg": { visibility: "visible" },
            "& [data-child-fold-slot]": { display: "none" },
          },
        }}
      >
        <ChildFoldBadges summary={summary} />
        <Box
          component="span"
          data-child-fold-chevron
          sx={{
            position: "relative",
            display: "inline-flex",
            alignItems: "center",
            justifyContent: "center",
            width: uiSize(16),
            height: uiSize(16),
            flexShrink: 0,
            borderRadius: `${UI_RADIUS.tail}px`,
            color: tokenVar(tone === "warning" ? "status.warning.fg" : "text.muted"),
            "& svg": { fontSize: UI_ICON.sm, width: UI_ICON.sm, height: UI_ICON.sm },
          }}
        >
          {expanded ? <ExpandLessOutlined /> : <ExpandMoreOutlined />}
          <Box
            component="span"
            data-child-fold-slot
            sx={{ position: "absolute", inset: 0, alignItems: "center", justifyContent: "center" }}
          >
            <Keycap keys="za" size="xs" sx={{ minWidth: uiSize(12), px: uiSize(1) }} />
          </Box>
        </Box>
      </Box>
    </HintTooltip>
  );
}
