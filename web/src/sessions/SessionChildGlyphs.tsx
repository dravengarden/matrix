import {
  CallSplitOutlined,
  PendingActionsOutlined,
  SubdirectoryArrowRightOutlined,
} from "@mui/icons-material";
import { Box } from "@mui/material";
import type React from "react";
import { waitingBackgroundTasks } from "../backgroundActivity";
import type { SessionMeta } from "../protocol";
import { StartupFailureGlyph, StatusDot } from "../SessionStatusDot";
import type { SessionChildRow } from "../sessionTree";
import { LoadingMark } from "../ui/primitives/StatusBadge";
import { tokenVar } from "../ui/themes/variables";
import { UI_ICON, uiSize } from "../ui/tokens/designTokens";

function childGlyphActive(s: SessionMeta): boolean {
  return (
    s.status === "busy" ||
    s.status === "starting" ||
    (s.awaiting?.delegations ?? 0) > 0 ||
    waitingBackgroundTasks(s.background_tasks, s.passive_background_tasks) > 0
  );
}

export function DesktopChildLeadingGlyph({ row }: { row: SessionChildRow }) {
  const s = row.session;
  const active = childGlyphActive(s);
  return (
    <Box
      component="span"
      sx={{
        display: "inline-flex",
        alignItems: "center",
        justifyContent: "center",
        width: uiSize(15),
        flexShrink: 0,
      }}
    >
      {s.startup_failed ? (
        <StartupFailureGlyph desktop />
      ) : row.needsAttention ? (
        <PendingActionsOutlined
          data-session-child-glyph="attention"
          sx={{
            fontSize: UI_ICON.sm,
            width: UI_ICON.sm,
            height: UI_ICON.sm,
            color: tokenVar("status.warning.fg"),
          }}
        />
      ) : row.relation === "forked" ? (
        <CallSplitOutlined
          data-session-child-glyph="forked"
          sx={{
            fontSize: UI_ICON.sm,
            width: UI_ICON.sm,
            height: UI_ICON.sm,
            color: tokenVar("status.warning.fg"),
          }}
        />
      ) : active ? (
        <Box component="span" data-session-child-glyph="task" sx={{ display: "inline-flex" }}>
          <LoadingMark
            tone="accent"
            size="sm"
            label="Running worker"
          />
        </Box>
      ) : (
        <SubdirectoryArrowRightOutlined
          data-session-child-glyph="task"
          sx={{
            fontSize: UI_ICON.sm,
            width: UI_ICON.sm,
            height: UI_ICON.sm,
            color: tokenVar(s.status === "running" ? "status.success.fg" : "text.muted"),
          }}
        />
      )}
    </Box>
  );
}

export function ChildLeadingGlyph({ row }: { row: SessionChildRow }): React.JSX.Element {
  const s = row.session;
  if (s.startup_failed) return <StartupFailureGlyph />;
  if (row.needsAttention) {
    return (
      <PendingActionsOutlined
        data-session-child-glyph="attention"
        sx={{ fontSize: "0.95rem", color: "warning.main", flexShrink: 0 }}
      />
    );
  }
  const active = childGlyphActive(s);
  if (active) {
    return (
      <StatusDot
        status={s.status}
        awaiting={s.awaiting}
        backgroundTasks={s.background_tasks}
        passiveBackgroundTasks={s.passive_background_tasks}
        providerUpdate={s.provider_update}
        resourceWait={s.resource_wait}
        resourceWaitKind={s.resource_wait_kind}
        resourceWaitAction={s.resource_wait_action}
      />
    );
  }
  if (row.relation === "forked") {
    return (
      <CallSplitOutlined
        data-session-child-glyph="forked"
        sx={{
          fontSize: "0.9rem",
          color: s.status === "running" ? "text.secondary" : "text.disabled",
          flexShrink: 0,
        }}
      />
    );
  }
  return (
    <SubdirectoryArrowRightOutlined
      data-session-child-glyph="task"
      sx={{
        fontSize: "0.9rem",
        color: s.status === "running" ? "success.main" : "text.disabled",
        flexShrink: 0,
      }}
    />
  );
}
