import { cssTint, tokenVar } from "./ui/themes/variables";
import { glyphSize } from "./surface/desktopSize";
import { approvalButtonSx } from "./approvalCardStyle";
import type { ReactNode } from "react";
import { Box, Button, Stack, Typography } from "@mui/material";
import AccountTree from "@mui/icons-material/AccountTree";
import {
  type CallApproval,
  type CallApprovalDecision,
  callApprovalDecisions,
  callApprovalPresetLabel,
  callApprovalReason,
  callApprovalTitle,
  useCallApprovalAnswer,
} from "./callApproval";
import { agentLabel } from "./agentTools";
import { requestStickToBottom, useSticky } from "./stickyStore";
import { frostedPanel, frostedPill } from "./frostedGlass";
import { haptic } from "./haptic";
import { useArrivalPressGuard } from "./arrivalPressGuard";

// Agent calls waiting for a person, in the same slot and material as the
// tool-permission overlay: the agent is blocked on this answer. "Allow once"
// admits only the waiting requests and keeps the session's policy (and its
// token cost) as it is; "Allow for this session" turns calls on in the
// session's Tools. Desktop draws it only while the Conversation pane's dock is
// folded away, with the same numbered slots as a tool permission.
export function CallApprovalOverlay({
  approval,
  sessionId,
  desktop,
}: {
  approval: CallApproval;
  sessionId: string;
  desktop?: {
    commands: (choices: { label: string; run: () => void }[], available: boolean) => ReactNode;
    keycap: (index: number, available: boolean) => ReactNode;
  };
}): React.JSX.Element {
  const sticky = useSticky(sessionId);
  const expanded = sticky || desktop !== undefined;
  const { busy, failure, answer: decide } = useCallApprovalAnswer(sessionId, approval);
  const request = `${String(approval.prompt_revision ?? 0)}:${(approval.request_ids ?? []).join(",")}`;
  const pressGuard = useArrivalPressGuard(`${sessionId}:${request}:${String(expanded)}`);
  const title = callApprovalTitle(approval);
  const answer = (decision: CallApprovalDecision): void => {
    if (busy) return;
    haptic();
    decide(decision);
  };
  const allowLabel = approval.requests === 1 ? "Allow once" : "Allow these calls";
  const decisionLabels: Record<CallApprovalDecision, string> = {
    once: allowLabel,
    session: "Allow for this session",
    decline: approval.reason === "launch_waiting" ? "Cancel" : "Decline",
  };
  const decisions = callApprovalDecisions(approval);
  const shown = approval.items.slice(0, 3);
  const more = approval.requests - shown.length;
  return (
    <Box
      data-call-approval-overlay
      data-approval-session={sessionId}
      data-approval-target={`approval:${approval.request_ids?.join(",") ?? String(approval.prompt_revision ?? 0)}`}
      data-approval-request={request}
      data-composer-stack-slot="status"
      {...pressGuard}
      sx={{
        position: "relative",
        display: "flex",
        justifyContent: "center",
        px: 2,
        width: "100%",
        minWidth: 0,
        boxSizing: "border-box",
        pointerEvents: "none",
        zIndex: 3,
      }}
    >
      {desktop?.commands(
        decisions.map((d) => ({ label: decisionLabels[d], run: () => answer(d) })),
        busy === null,
      )}
      {expanded ? (
        <Box
          role="dialog"
          aria-label={title}
          sx={(t) => ({
            pointerEvents: "auto",
            width: "100%",
            maxWidth: 460,
            p: 1.5,
            borderRadius: 2.5,
            ...frostedPanel(t),
            backgroundImage: `linear-gradient(0deg, ${cssTint(
              tokenVar("accent.solid"),
              t.palette.mode === "dark" ? 0.16 : 0.12,
            )}, ${cssTint(tokenVar("accent.solid"), t.palette.mode === "dark" ? 0.16 : 0.12)})`,
          })}
        >
          <Stack
            direction="row"
            spacing={1}
            alignItems="center"
            sx={{ color: "primary.main", mb: 0.5 }}
          >
            <AccountTree fontSize="small" sx={{ flexShrink: 0 }} />
            <Typography variant="subtitle2" sx={{ fontWeight: 700 }}>
              {title}
            </Typography>
          </Stack>
          <Typography variant="body2" sx={{ color: "text.secondary", mb: 1 }}>
            {callApprovalReason(approval)} Calls start read-only reviewers and use tokens.
          </Typography>
          <Stack
            component="ul"
            spacing={0.5}
            sx={{
              m: 0,
              mb: 1.5,
              px: 1,
              py: 0.75,
              listStyle: "none",
              borderRadius: 1,
              bgcolor: "action.hover",
              color: "text.primary",
              fontSize: "0.875rem",
            }}
          >
            {shown.map((item, index) => (
              <Box component="li" key={index} sx={{ display: "flex", gap: 1, minWidth: 0 }}>
                <Box component="span" sx={{ fontWeight: 650, flexShrink: 0 }}>
                  {agentLabel(item.agent)}
                  {item.preset ? ` · ${callApprovalPresetLabel(item.preset)}` : ""}
                </Box>
                <Box
                  component="span"
                  sx={{
                    color: "text.secondary",
                    overflow: "hidden",
                    textOverflow: "ellipsis",
                    whiteSpace: "nowrap",
                  }}
                >
                  {item.purpose.replace("_", " ")} · {item.summary}
                </Box>
              </Box>
            ))}
            {more > 0 && (
              <Box component="li" sx={{ color: "text.secondary" }}>
                +{more} more
              </Box>
            )}
          </Stack>
          <Stack spacing={1}>
            {decisions.map((decision, index) => (
              <Button
                key={decision}
                fullWidth
                disableElevation
                variant={decision === "once" ? "contained" : "outlined"}
                color={decision === "decline" ? "error" : "primary"}
                disabled={busy !== null}
                endIcon={desktop?.keycap(index, busy === null)}
                onClick={(): void => answer(decision)}
                sx={buttonSx}
              >
                {decisionLabels[decision]}
              </Button>
            ))}
          </Stack>
          {failure && (
            <Typography role="alert" variant="body2" sx={{ color: "error.main", mt: 1 }}>
              {failure}
            </Typography>
          )}
        </Box>
      ) : (
        <Stack
          role="status"
          direction="row"
          alignItems="center"
          spacing={1}
          onClick={(): void => {
            haptic();
            requestStickToBottom(sessionId);
          }}
          sx={(t) => ({
            pointerEvents: "auto",
            cursor: "pointer",
            maxWidth: "100%",
            px: 2,
            py: 0.5,
            minHeight: 36,
            borderRadius: 999,
            userSelect: "none",
            WebkitUserSelect: "none",
            ...frostedPill(t, t.palette.primary.main),
          })}
        >
          <AccountTree
            sx={{
              fontSize: glyphSize(18),
              color: "primary.main",
              flexShrink: 0,
            }}
          />
          <Typography
            variant="body2"
            sx={{
              fontWeight: 600,
              color: "primary.main",
              whiteSpace: "nowrap",
            }}
          >
            {approval.reason === "launch_waiting" ? title : "Call approval needed"}
          </Typography>
        </Stack>
      )}
    </Box>
  );
}

const buttonSx = approvalButtonSx;
