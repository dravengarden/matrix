import { uiSize } from "../ui/tokens/designTokens";
import VisibilityRounded from "@mui/icons-material/VisibilityRounded";
import { Box, Chip, Stack, Typography } from "@mui/material";
import { mobileComposerPanelHeaderMinHeight } from "../mobileComposerPrimitives";
import { desktopSize, glyphSize } from "../surface/desktopSize";
import {
  formatSupervisorReset,
  supervisorNoticeHeadline,
  type SupervisorNoticeData,
} from "./format";

export interface SessionSupervisorNoticeViewProps {
  readonly notice: SupervisorNoticeData;
  readonly desktop?: boolean | undefined;
  readonly nowMs?: number | undefined;
}

/**
 * Compact paint-only notice strip shown when an opted-in session (or its
 * watched delegated child) waits on a confirmed quota hold.
 * Displays the reason, known reset time, and the owner's other usable agents.
 */
export function SessionSupervisorNoticeView({
  notice,
  desktop = false,
  nowMs,
}: SessionSupervisorNoticeViewProps): React.JSX.Element {
  const headline = supervisorNoticeHeadline(notice);
  const resetText = formatSupervisorReset(notice.resetAtMs, nowMs);
  const agents = notice.usableAgents;

  return (
    <Stack
      data-session-supervisor-notice={notice.caseKind}
      data-composer-stack-slot="supervisor"
      role="status"
      aria-live="polite"
      spacing={0.5}
      sx={{
        flexShrink: 0,
        width: "100%",
        minWidth: 0,
        boxSizing: "border-box",
        px: desktop ? 1 : 1.5,
        py: desktop ? 0.5 : 0.75,
        minHeight: desktop ? desktopSize(28) : mobileComposerPanelHeaderMinHeight,
        ...(desktop && { borderBottom: 1, borderColor: "divider" }),
      }}
    >
      <Stack direction="row" alignItems="center" spacing={0.75} sx={{ minWidth: 0 }}>
        <VisibilityRounded sx={{ fontSize: glyphSize(16), flexShrink: 0, color: "warning.main" }} />
        <Typography
          variant="caption"
          component="span"
          sx={{ flex: 1, minWidth: 0, color: "text.secondary", overflowWrap: "anywhere" }}
        >
          <Box component="span" sx={{ color: "text.primary", fontWeight: 650 }}>
            Supervisor
          </Box>
          {` · ${headline} · ${resetText}`}
        </Typography>
      </Stack>
      <Stack
        direction="row"
        alignItems="center"
        spacing={0.5}
        useFlexGap
        flexWrap="wrap"
        sx={{ pl: desktop ? 2.75 : 2.75, minWidth: 0 }}
      >
        <Typography variant="caption" color="text.secondary">
          {agents.length > 0 ? "Usable agents:" : "No other usable agents"}
        </Typography>
        {agents.slice(0, 4).map((agent) => (
          <Chip
            key={agent.agentId}
            size="small"
            variant="outlined"
            label={`${agent.name} (${agent.providerId})`}
            sx={{ height: uiSize(20), "& .MuiChip-label": { px: 0.75, fontSize: "0.7rem" } }}
          />
        ))}
        {agents.length > 4 && (
          <Typography variant="caption" color="text.secondary">
            {`+${String(agents.length - 4)} more`}
          </Typography>
        )}
      </Stack>
    </Stack>
  );
}
