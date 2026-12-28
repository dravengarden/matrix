import { notifyLineageChanged } from "../ancestorHistory";
import { ClearBranchNotice } from "../ClearBranchNotice";
import { useCallback, useMemo, useState } from "react";
import {
  Box,
  Button,
  Dialog,
  DialogActions,
  DialogContent,
  DialogContentText,
  DialogTitle,
} from "@mui/material";
import { resolveSessionAction, type SessionAction } from "../agentCommands";
import { StopConfirmDialog } from "../Composer";
import {
  compactTooltip,
  recordedContextUsageAt,
  serverContextReading,
} from "../contextUsageRecord";
import { ConfirmConsequence } from "../ConfirmConsequence";
import { importantHaptic } from "../haptic";
import { Kbd, useConfirmEnter } from "../Kbd";
import { SessionActionConfirmSheet } from "../SessionActionConfirmSheet";
import { useSessionActionProgress } from "../useSessionActionProgress";
import type { SessionActionOwner } from "../sessionActionWait";
import { ENTER_LABEL, MOD_LABEL } from "../platform";
import type { Status } from "../protocol";
import { cancelTurn, resetSession, submitPrompt, useDesktopSessionById, useDesktopTopBarTimeline } from "./useDesktopStoreControllers";
import { useCompactionContext } from "../useCompactionContext";
import { type DesktopCommand, useDesktopCommand } from "./commands/DesktopCommandProvider";
import { DESKTOP_SHORTCUTS } from "./commands/workspaceShortcuts";
import { desktopDialogSlotProps, InstantModalTransition, isImeBlockedEscape } from "./DesktopModal";

export interface DesktopSessionActions {
  /** Absent when the Provider has no compact command. */
  compact?: {
    used: number;
    size: number;
    /** A completed compaction left the reading as history. */
    stale: boolean;
    running: boolean;
    title: string;
    open: () => void;
  };
  /** Absent when the Provider has no clear command. */
  clear?: { open: () => void };
  stop: { busy: boolean; open: () => void };
  /** The confirmations; render once beside the controls. */
  dialogs: React.JSX.Element;
}

/**
 * Compact, Clear and Stop act on the conversation the Prompt writes into, so
 * they live in its delivery row. Keys: `Mod+Shift+.` and `Mod+Shift+L` while
 * the Prompt owns focus (its editor included), so they never fire from
 * another pane; Stop's `Mod+.` runs from anywhere, an emergency key.
 */
/** Compact and Clear run only while the Prompt (its editor too) owns focus. */
const PROMPT_SCOPE: Pick<DesktopCommand, "allowInEditor" | "contexts" | "regions"> = {
  allowInEditor: true,
  contexts: ["prompt"],
  regions: ["prompt.composer"],
};

export function useDesktopSessionActions(sessionId: string, status: Status): DesktopSessionActions {
  const session = useDesktopSessionById(sessionId);
  const timeline = useDesktopTopBarTimeline(sessionId);
  const [open, setOpen] = useState<"compact" | "clear" | "stop" | null>(null);
  const close = useCallback((): void => setOpen(null), []);
  const resolve = (kind: "compact" | "clear"): SessionAction | null =>
    resolveSessionAction(
      kind,
      session?.provider ?? "",
      timeline.availableCommands,
      session?.provider_version,
      session?.provider_generation_digest,
      session?.next_compact,
    );
  const compactAction = useMemo(
    () => resolve("compact"),
    [
      timeline.availableCommands,
      session?.provider,
      session?.provider_version,
      session?.provider_generation_digest,
      session?.next_compact,
    ],
  );
  const clearAction = useMemo(
    () => resolve("clear"),
    [
      timeline.availableCommands,
      session?.provider,
      session?.provider_version,
      session?.provider_generation_digest,
    ],
  );
  const busy = status === "busy";
  const compacting = busy && timeline.compactingTail;
  const context = useCompactionContext({
    sessionId,
    status,
    ...serverContextReading(session),
    completionSeq: timeline.completionSeq,
  });
  const queuedAfterTurn = status === "busy" || status === "starting";

  const confirmCompact = useCallback((): void => {
    setOpen(null);
    if (compactAction?.command) {
      context.beginRefresh();
      submitPrompt(sessionId, compactAction.command, []);
    }
  }, [compactAction?.command, context.beginRefresh, sessionId]);
  useConfirmEnter(open === "compact", confirmCompact);
  const clearProgress = useSessionActionProgress(open === "clear", close);
  const confirmClear = useCallback(async (owner: SessionActionOwner): Promise<void> => {
    try {
      await resetSession(sessionId, owner);
      notifyLineageChanged(sessionId);
    } finally {
      setOpen((previous) => previous === "clear" ? null : previous);
    }
  }, [sessionId]);

  const hasCompact = compactAction !== null;
  const hasClear = clearAction !== null;
  const compactCommand = useMemo<DesktopCommand>(
    () => ({
      id: "prompt.compact",
      title: "Compact Conversation",
      group: "Prompt",
      shortcut: DESKTOP_SHORTCUTS.compact,
      ...PROMPT_SCOPE,
      when: () => hasCompact && !compacting,
      disabledReason: compacting ? "Compacting…" : "This agent has no compact command",
      run: () => setOpen("compact"),
    }),
    [compacting, hasCompact],
  );
  useDesktopCommand(compactCommand);
  const clearCommand = useMemo<DesktopCommand>(
    () => ({
      id: "prompt.clear",
      title: "Clear Conversation",
      group: "Prompt",
      shortcut: DESKTOP_SHORTCUTS.clear,
      ...PROMPT_SCOPE,
      when: () => hasClear,
      disabledReason: "This agent has no clear command",
      run: () => setOpen("clear"),
    }),
    [hasClear],
  );
  useDesktopCommand(clearCommand);
  const stopCommand = useMemo<DesktopCommand>(
    () => ({
      id: "session.stop",
      title: "Stop Current Turn",
      group: "Global",
      shortcut: DESKTOP_SHORTCUTS.stop,
      allowInEditor: true,
      when: () => busy,
      disabledReason: "No turn is running",
      // The browser's own Mod+. must never fire while a turn is idle.
      consumeWhenDisabled: true,
      run: () => setOpen("stop"),
    }),
    [busy],
  );
  useDesktopCommand(stopCommand);

  const provider = session?.provider ?? "the agent";
  const dialogs = (
    <>
      {open === "compact" && <Dialog open onClose={(e, r) => { if (!isImeBlockedEscape(e, r)) close(); }} maxWidth="xs" fullWidth disableScrollLock slots={{ transition: InstantModalTransition }} slotProps={desktopDialogSlotProps({ onClose: close })}>
        <DialogTitle>Compact conversation?</DialogTitle>
        <DialogContent>
          <DialogContentText>{compactAction?.detail}</DialogContentText>
          {compactAction?.command && (
            <ConfirmConsequence>
              Sends{" "}
              <Box
                component="code"
                sx={{
                  px: 0.5,
                  py: 0.125,
                  borderRadius: 0.75,
                  bgcolor: "action.hover",
                }}
              >
                {compactAction.command}
              </Box>{" "}
              to {provider}
              {queuedAfterTurn ? " (queued after the current turn)" : ""}.
            </ConfirmConsequence>
          )}
        </DialogContent>
        <DialogActions>
          <Button color="inherit" onClick={close} sx={{ textTransform: "none" }}>
            Cancel
            <Kbd keys="Esc" />
          </Button>
          <Button variant="contained" onClick={confirmCompact} sx={{ textTransform: "none" }}>
            Compact
            <Kbd keys={`${MOD_LABEL}${ENTER_LABEL}`} />
          </Button>
        </DialogActions>
      </Dialog>}
      {open === "clear" && (
        <SessionActionConfirmSheet
          open
          title="Clear conversation?"
          label="Clear"
          pendingLabel="Clearing conversation…"
          phase={clearProgress.phase}
          onClose={clearProgress.dismiss}
          onConfirm={() => clearProgress.start(confirmClear)}
        >
          <DialogContentText>{clearAction?.detail}</DialogContentText>
          <ConfirmConsequence tone="error" irreversible>Resets {provider} to a fresh context now{queuedAfterTurn ? " (ends the current turn)" : ""}.</ConfirmConsequence>
          <ClearBranchNotice sessionId={sessionId} />
        </SessionActionConfirmSheet>
      )}
      {open === "stop" && busy && <StopConfirmDialog
        open
        onClose={close}
        onConfirm={(): void => {
          importantHaptic();
          cancelTurn(sessionId);
          setOpen(null);
        }}
      />}
    </>
  );

  return {
    ...(compactAction && {
      compact: {
        used: context.used,
        size: context.size,
        stale: context.stale,
        running: compacting,
        title: context.refreshing
          ? "Updating context usage…"
          : compacting
            ? "Compacting…"
            : compactTooltip(context, recordedContextUsageAt(session)),
        open: () => setOpen("compact"),
      },
    }),
    ...(clearAction && { clear: { open: () => setOpen("clear") } }),
    stop: { busy, open: () => setOpen("stop") },
    dialogs,
  };
}
