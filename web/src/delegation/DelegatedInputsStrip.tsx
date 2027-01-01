import { cssTint, tokenVar } from "../ui/themes/variables";
import { Box, ButtonBase, Typography } from "@mui/material";
import ChevronRight from "@mui/icons-material/ChevronRight";
import ExpandMore from "@mui/icons-material/ExpandMore";
import PendingActionsOutlined from "@mui/icons-material/PendingActionsOutlined";
import { type ReactNode, useEffect } from "react";
import { useArrivalPressGuard } from "../arrivalPressGuard";
import { haptic } from "../haptic";
import {
  mobileComposerPanelFrameSx,
  mobileComposerPanelHeaderMinHeight,
} from "../mobileComposerPrimitives";
import {
  MicroBadge,
  Text,
  UI_BORDER,
  UI_HIT_TARGET,
  UI_ICON,
  UI_SPACE,
  UI_WEIGHT,
  uiFocusControlChromeSx,
  uiHoverRow,
  uiSize,
  useUiTokens,
} from "../ui";
import { useSettledState } from "../settledState";
import { DelegatedInputRows } from "../transcript/DelegatedInputRows";
import {
  type DelegatedInput,
  delegatedInputsHeadline,
  delegatedInputsIdentity,
} from "./delegatedInputsModel";
import { openDelegatedTask, useDelegatedInputs } from "./useDelegatedInputs";

function DesktopStripHeader({
  headline,
  requests,
  expanded,
  onToggle,
}: {
  headline: string;
  requests: number;
  expanded: boolean;
  onToggle: () => void;
}) {
  const tokens = useUiTokens();
  const Chevron = expanded ? ExpandMore : ChevronRight;
  return (
    <ButtonBase
      disableRipple
      aria-expanded={expanded}
      aria-label={`${headline}. ${expanded ? "Collapse" : "Expand"}`}
      onClick={() => {
        haptic();
        onToggle();
      }}
      sx={{
        width: "100%",
        minHeight: uiSize(UI_HIT_TARGET.row),
        justifyContent: "flex-start",
        px: uiSize(UI_SPACE.sm),
        gap: uiSize(UI_SPACE.sm),
        textAlign: "left",
        minWidth: 0,
        ...uiHoverRow(tokens, false),
        ...uiFocusControlChromeSx(true),
      }}
    >
      <Chevron sx={{ fontSize: UI_ICON.xs, color: tokens.text.secondary }} />
      <Text role="caption" weight={UI_WEIGHT.strong} truncate>
        {headline}
      </Text>
      <MicroBadge
        id="delegated-requests"
        label="Requests waiting on you"
        count={requests}
        tone="warning"
        tooltip={false}
      />
    </ButtonBase>
  );
}

/** "N sub-tasks need your input" above the composer, in the Queue/Drafts
 *  panel family: a one-line header that expands to the same rows the
 *  transcript shows under the delegated-task line. Paint-only chrome (no
 *  transform, blur or shadow): the Mobile composer rides the swipe peek. */
export function DelegatedInputsStripView({
  inputs,
  desktop,
  expanded,
  onToggle,
  rows,
}: {
  inputs: readonly DelegatedInput[];
  desktop: boolean;
  expanded: boolean;
  onToggle: () => void;
  rows: ReactNode;
}): React.JSX.Element {
  const headline = delegatedInputsHeadline(inputs);
  const requests = inputs.length;
  const tasks = new Set(inputs.map((entry) => entry.input.child)).size;
  return (
    <Box
      data-delegated-inputs-strip={desktop ? "desktop" : "mobile"}
      data-composer-stack-slot={desktop ? undefined : "inputs"}
      data-mobile-input-context={desktop ? undefined : "inputs"}
      sx={(t) => ({
        flexShrink: 0,
        minWidth: 0,
        ...(desktop
          ? { borderBottom: UI_BORDER.subtle, bgcolor: tokenVar("surface.panel") }
          : {
              ...mobileComposerPanelFrameSx,
              bgcolor: cssTint(
                tokenVar("status.warning.solid"),
                t.palette.mode === "dark" ? 0.14 : 0.1,
              ),
            }),
      })}
    >
      {desktop ? (
        <DesktopStripHeader
          headline={headline}
          requests={requests}
          expanded={expanded}
          onToggle={onToggle}
        />
      ) : (
        <ButtonBase
          disableRipple
          aria-expanded={expanded}
          aria-label={`${headline}. ${expanded ? "Collapse" : "Expand"}`}
          onClick={(): void => {
            haptic();
            onToggle();
          }}
          sx={{
            width: "100%",
            minHeight: mobileComposerPanelHeaderMinHeight,
            justifyContent: "flex-start",
            textAlign: "left",
            gap: 0.75,
            pl: 0.5,
            pr: 1,
            touchAction: "manipulation",
            "&:active": { bgcolor: "action.hover" },
          }}
        >
          <Box
            component="span"
            sx={{
              display: "inline-flex",
              alignItems: "center",
              justifyContent: "center",
              width: uiSize(28),
              height: uiSize(28),
              color: "text.secondary",
              flexShrink: 0,
            }}
          >
            {expanded ? <ExpandMore fontSize="small" /> : <ChevronRight fontSize="small" />}
          </Box>
          <PendingActionsOutlined
            sx={{ fontSize: "1.1rem", color: "warning.main", flexShrink: 0 }}
          />
          <Typography variant="caption" noWrap sx={{ fontWeight: 600, minWidth: 0 }}>
            {headline}
          </Typography>
          {requests > tasks && (
            <Typography variant="caption" color="text.secondary" sx={{ flexShrink: 0 }}>
              · {requests} requests
            </Typography>
          )}
        </ButtonBase>
      )}
      {expanded && (
        <Box
          data-delegated-inputs-strip-rows
          sx={{
            borderTop: 1,
            borderColor: "divider",
            maxHeight: desktop ? "min(40vh, 360px)" : "min(42vh, 340px)",
            overflowY: "auto",
            overscrollBehavior: "contain",
          }}
        >
          {rows}
        </Box>
      )}
    </Box>
  );
}

export const REVEAL_DELEGATED_INPUTS_EVENT = "cowboy:reveal-delegated-inputs";

export function DelegatedInputsStrip({
  sessionId,
  desktop,
}: {
  sessionId: string;
  desktop: boolean;
}): React.JSX.Element | null {
  const inputs = useDelegatedInputs(sessionId);
  const pressGuard = useArrivalPressGuard(delegatedInputsIdentity(inputs));
  const [dismissedKeysBySession, setDismissedKeysBySession] = useSettledState<
    Record<string, ReadonlySet<string>>
  >({});

  useEffect(() => {
    const onReveal = (event: Event): void => {
      const target = (event as CustomEvent<{ sessionId?: string }>).detail?.sessionId;
      if (!target) return;
      setDismissedKeysBySession((prev) => {
        if (!(target in prev)) return prev;
        const next = { ...prev };
        delete next[target];
        return next;
      });
    };
    globalThis.addEventListener(REVEAL_DELEGATED_INPUTS_EVENT, onReveal);
    return () => globalThis.removeEventListener(REVEAL_DELEGATED_INPUTS_EVENT, onReveal);
  }, []);

  useEffect(() => {
    setDismissedKeysBySession((prev) => {
      const known = prev[sessionId];
      if (!known) return prev;
      if (inputs.length === 0) {
        const next = { ...prev };
        delete next[sessionId];
        return next;
      }
      const activeKeys = new Set(inputs.map((entry) => entry.key));
      let pruned = false;
      const retained = new Set<string>();
      for (const key of known) {
        if (activeKeys.has(key)) retained.add(key);
        else pruned = true;
      }
      if (!pruned) return prev;
      const next = { ...prev };
      if (retained.size === 0) delete next[sessionId];
      else next[sessionId] = retained;
      return next;
    });
  }, [sessionId, inputs]);

  if (inputs.length === 0) return null;
  const dismissed = dismissedKeysBySession[sessionId];
  const expanded = inputs.some((entry) => !dismissed?.has(entry.key));
  const onToggle = (): void => {
    setDismissedKeysBySession((prev) => {
      const next = { ...prev };
      if (expanded) next[sessionId] = new Set(inputs.map((entry) => entry.key));
      else delete next[sessionId];
      return next;
    });
  };
  return (
    <DelegatedInputsStripView
      inputs={inputs}
      desktop={desktop}
      expanded={expanded}
      onToggle={onToggle}
      rows={
        <Box {...pressGuard}>
          <DelegatedInputRows
            inputs={inputs}
            desktop={desktop}
            variant="flat"
            onOpenTask={openDelegatedTask}
          />
        </Box>
      }
    />
  );
}
