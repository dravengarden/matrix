import type { AgentSelection } from "./api/agents";
import { CockpitTextField } from "./desktop/modalCockpitViews";
import { MenuItem, Stack, Typography } from "@mui/material";
import { memo, type RefObject, useEffect, useMemo, useRef, useState } from "react";
import { notifyLineageChanged } from "./ancestorHistory";
import { announceDraft, composerDraftIsEmpty, getDraft, setDraft } from "./draftStore";
import { derive } from "./derive";
import type { ForkConfig } from "./ForkConfiguration";
import type { MachineSummary, SessionMeta } from "./protocol";
import { duplicateMode, duplicateSession, forkAvailability, forkSession } from "./sessionFork";
import { requestPickSession } from "./sessionPickRequest";
import {
  closeSessionSettings,
  type ForkPointSelection,
  SESSION_NEW_FROM_EVENT,
  takeNewFromRequestDetail,
} from "./sessionSettingsOpen";
import { useForkSessionTimeline } from "./useForkPointsStore";
import {
  completedTurnForkPointMap,
  formatTurnForkLabel,
  latestContextClearSeq,
  type TurnForkPoint,
} from "./turnForkPoints";
import { newUuid } from "./uuid";

export const LATEST_FORK_POINT_KEY = "latest";

export type PendingSettingsFork =
  | { mode: "fork"; agent_id?: string; overrides?: AgentSelection["overrides"]; operation: string; messageId?: string | undefined; config: ForkConfig }
  | {
      mode: "linked";
      operation: string;
      body: {
        agent_id?: string;
        overrides?: AgentSelection["overrides"];
        provider: string;
        provider_account_id: string;
        preset: string | null;
        inherit_settings: boolean;
        config: ForkConfig;
        before_seq?: number | undefined;
        include_uncommitted?: boolean;
      };
    };

export function buildSettingsForkAttempt(input: {
  agentId?: string | undefined;
  agentOverrides?: AgentSelection["overrides"];
  forkMode: "fork" | "linked";
  provider: string;
  account: string;
  preset: string | undefined;
  inheritSettings: boolean;
  overrides: ForkConfig;
  effectiveIncludeUncommitted: boolean | undefined;
  forkPoint?: Pick<TurnForkPoint, "messageId" | "beforeSeq"> | null | undefined;
}): PendingSettingsFork {
  if (input.forkMode === "fork") {
    return {
      mode: "fork",
      ...(input.agentId ? { agent_id: input.agentId, overrides: input.agentOverrides } : {}),
      operation: `duplicate-${newUuid()}`,
      ...(input.forkPoint?.messageId ? { messageId: input.forkPoint.messageId } : {}),
      config: input.overrides,
    };
  }
  return {
    mode: "linked",
    operation: `duplicate-${newUuid()}`,
    body: {
      ...(input.agentId ? { agent_id: input.agentId, overrides: input.agentOverrides } : {}),
      provider: input.provider,
      provider_account_id: input.account,
      preset: input.preset || null,
      inherit_settings: input.inheritSettings,
      config: input.overrides,
      ...(input.forkPoint ? { before_seq: input.forkPoint.beforeSeq } : {}),
      ...(input.effectiveIncludeUncommitted !== undefined
        ? { include_uncommitted: input.effectiveIncludeUncommitted }
        : {}),
    },
  };
}

export function submitSettingsFork(sessionId: string, attempt: PendingSettingsFork) {
  return attempt.mode === "fork"
    ? forkSession(sessionId, {
        agent_id: attempt.agent_id,
        overrides: attempt.overrides,
        operation: attempt.operation,
        ...(attempt.messageId ? { messageId: attempt.messageId } : {}),
        config: attempt.config,
      })
    : duplicateSession(sessionId, attempt.body, attempt.operation);
}

/** Coordinates Replace-or-fork expansion, pre-selected turn requests (from
 *  Desktop hover or session menus), and scroll reveal into view. */
export function useNewFromDisclosure(
  sessionId: string,
  hasData: boolean,
  inlineLinks: boolean,
  actionsRef: RefObject<HTMLDivElement | null>,
  onReopen: () => void,
): {
  open: boolean;
  setOpen: React.Dispatch<React.SetStateAction<boolean>>;
  requestedForkPoint: ForkPointSelection | null;
  toggleOpen: () => void;
} {
  const [open, setOpen] = useState(false);
  const [reveal, setReveal] = useState(false);
  const [requestedForkPoint, setRequestedForkPoint] = useState<ForkPointSelection | null>(null);

  useEffect(() => {
    const take = (event?: Event) => {
      const detail = takeNewFromRequestDetail(sessionId);
      if (!detail.matched) return;
      // On mount useSessionContext is already reading this session. Later
      // requests must revalidate even if the form was previously displayed.
      if (event) onReopen();
      setRequestedForkPoint(detail.forkPoint ?? null);
      setOpen(true);
      setReveal(true);
    };
    take();
    document.addEventListener(SESSION_NEW_FROM_EVENT, take);
    return () => document.removeEventListener(SESSION_NEW_FROM_EVENT, take);
  }, [sessionId, onReopen]);

  const ready = open && hasData;
  useEffect(() => {
    if (!reveal || !ready) return undefined;
    const show = () => {
      const target = actionsRef.current;
      if (!target) return;
      if (
        inlineLinks &&
        target.parentElement?.firstElementChild === target &&
        target.parentElement.previousElementSibling === null
      ) {
        return;
      }
      target.scrollIntoView({ block: "start" });
    };
    const frame = requestAnimationFrame(show);
    const settled = setTimeout(() => {
      show();
      setReveal(false);
    }, 400);
    return () => {
      cancelAnimationFrame(frame);
      clearTimeout(settled);
    };
  }, [actionsRef, inlineLinks, reveal, ready]);

  return {
    open,
    setOpen,
    requestedForkPoint,
    toggleOpen: () => {
      if (!open) onReopen();
      setRequestedForkPoint(null);
      setOpen((value) => !value);
    },
  };
}

/** Tracks completed turn-final fork points for a session and keeps any
 *  pre-selected turn synchronized while clearing it on context reset. */
export function useSessionForkPoints(
  session: Pick<SessionMeta, "id" | "status">,
  initialForkPoint: ForkPointSelection | null | undefined,
): {
  turns: TurnForkPoint[];
  selectedKey: string;
  selectKey: (key: string) => void;
  selectedTurn: TurnForkPoint | null;
} {
  const timeline = useForkSessionTimeline(session.id);
  const sourceBusy = session.status === "busy" || session.status === "starting";
  const items = useMemo(() => derive(timeline), [timeline]);
  const turns = useMemo(
    () => [...completedTurnForkPointMap(items, sourceBusy).values()],
    [items, sourceBusy],
  );
  const clearSeq = useMemo(() => latestContextClearSeq(items), [items]);
  const [selectedKey, setSelectedKey] = useState<string>(
    initialForkPoint?.itemKey ?? LATEST_FORK_POINT_KEY,
  );

  useEffect(() => {
    setSelectedKey(initialForkPoint?.itemKey ?? LATEST_FORK_POINT_KEY);
  }, [initialForkPoint, session.id]);

  const syntheticSelected = useMemo((): TurnForkPoint | null => {
    if (!initialForkPoint) return null;
    if (clearSeq !== null && clearSeq >= initialForkPoint.beforeSeq) return null;
    return {
      turnNumber: initialForkPoint.turnNumber ?? Math.max(1, turns.length),
      itemKey: initialForkPoint.itemKey,
      messageId: initialForkPoint.messageId,
      beforeSeq: initialForkPoint.beforeSeq,
      promptPreview: initialForkPoint.promptPreview || "Selected response",
      answerPreview: "",
    };
  }, [clearSeq, initialForkPoint, turns.length]);

  const selectedTurn = useMemo((): TurnForkPoint | null => {
    if (selectedKey === LATEST_FORK_POINT_KEY) return null;
    const live = turns.find((turn) => turn.itemKey === selectedKey);
    if (live) return live;
    if (syntheticSelected && syntheticSelected.itemKey === selectedKey) return syntheticSelected;
    return null;
  }, [selectedKey, syntheticSelected, turns]);

  useEffect(() => {
    if (selectedKey !== LATEST_FORK_POINT_KEY && selectedTurn === null) {
      setSelectedKey(LATEST_FORK_POINT_KEY);
    }
  }, [selectedKey, selectedTurn]);

  return {
    turns,
    selectedKey: selectedTurn ? selectedKey : LATEST_FORK_POINT_KEY,
    selectKey: setSelectedKey,
    selectedTurn,
  };
}

/** Computes effective fork mode, busy/queue waiting rules, and idempotent fork
 *  execution for `NewSessionForm`. */
export function useSettingsForkPlan(input: {
  session: SessionMeta;
  machines: readonly MachineSummary[];
  supportsWorkspaceMode: boolean;
  sourceAccount: string;
  agentId?: string | undefined;
  agentOverrides?: AgentSelection["overrides"];
  provider: string;
  account: string;
  preset: string | undefined;
  inheritSettings: boolean;
  overrides: ForkConfig;
  copyUncommitted: boolean;
  queued: number;
  selectedTurn: TurnForkPoint | null;
  onForked: () => void;
}) {
  const { session, machines, selectedTurn, supportsWorkspaceMode } = input;
  const fork = forkAvailability(session, machines);
  const baseForkMode = duplicateMode({
    sourceProvider: session.provider,
    sourceAccount: input.sourceAccount,
    provider: input.provider,
    account: input.account,
    forkAvailable: fork !== null && !input.preset && input.inheritSettings,
  });
  const forkMode: "fork" | "linked" =
    baseForkMode === "fork" && (!selectedTurn || Boolean(selectedTurn.messageId))
      ? "fork"
      : "linked";
  const sourceBusy = session.status === "busy" || session.status === "starting";
  const waitForTurn = selectedTurn === null && forkMode === "fork" && fork === "busy";
  const forkWaits = waitForTurn || (selectedTurn === null && forkMode === "fork" && input.queued > 0);
  const effectiveIncludeUncommitted = supportsWorkspaceMode
    ? sourceBusy
      ? false
      : input.copyUncommitted
    : undefined;
  const choiceSignature = JSON.stringify([
    input.agentId,
    input.agentOverrides,
    input.provider,
    input.account,
    input.preset,
    input.inheritSettings,
    input.overrides,
    input.copyUncommitted,
    selectedTurn?.itemKey ?? LATEST_FORK_POINT_KEY,
  ]);
  const pendingForkRef = useRef<{ signature: string; attempt: PendingSettingsFork } | null>(null);

  const executeFork = async (): Promise<void> => {
    if (pendingForkRef.current?.signature !== choiceSignature) {
      pendingForkRef.current = {
        signature: choiceSignature,
        attempt: buildSettingsForkAttempt({
          forkMode,
          agentId: input.agentId,
          agentOverrides: input.agentOverrides,
          provider: input.provider,
          account: input.account,
          preset: input.preset,
          inheritSettings: input.inheritSettings,
          overrides: input.overrides,
          effectiveIncludeUncommitted,
          forkPoint: selectedTurn,
        }),
      };
    }
    const receipt = await submitSettingsFork(session.id, pendingForkRef.current.attempt);
    pendingForkRef.current = null;
    if (
      selectedTurn === null &&
      receipt.session_id !== session.id &&
      !composerDraftIsEmpty(session.id) &&
      composerDraftIsEmpty(receipt.session_id)
    ) {
      const sourceDraft = getDraft(session.id);
      setDraft(receipt.session_id, {
        text: sourceDraft.text,
        attachments: [...sourceDraft.attachments],
      });
      announceDraft(receipt.session_id);
    }
    notifyLineageChanged(session.id);
    notifyLineageChanged(receipt.session_id);
    input.onForked();
    closeSessionSettings(session.id);
    requestPickSession(receipt.session_id, receipt.session ?? undefined, { beforeSeq: selectedTurn?.beforeSeq });
  };

  return {
    forkMode,
    sourceBusy,
    waitForTurn,
    forkWaits,
    executeFork,
  };
}

/** Compact turn selector inside Replace or fork so both Mobile and Desktop can
 *  branch from any completed turn without putting noisy controls in the transcript. */
export const ForkPointPicker = memo(function ForkPointPicker({
  turns,
  selectedKey,
  selectedTurn,
  sourceBusy,
  disabled,
  desktop,
  compact = false,
  onChange,
}: {
  turns: readonly TurnForkPoint[];
  selectedKey: string;
  selectedTurn: TurnForkPoint | null;
  sourceBusy: boolean;
  disabled: boolean;
  desktop: boolean;
  compact?: boolean;
  onChange: (key: string) => void;
}): React.JSX.Element | null {
  const [open, setOpen] = useState(false);
  if (!compact && turns.length === 0 && !selectedTurn) return null;
  // MUI clones every Select child even while closed. Keep only the current
  // value and Latest until the user actually opens the history menu.
  const newestFirst = open ? [...turns].reverse() : [];
  const hasSynthetic =
    selectedTurn !== null && !newestFirst.some((turn) => turn.itemKey === selectedTurn.itemKey);
  const newestCompletedKey = turns.at(-1)?.itemKey;

  const renderLabel = (): string => {
    if (!selectedTurn) return "Whole conversation (latest)";
    return compact ? `Turn ${selectedTurn.turnNumber}` : formatTurnForkLabel(selectedTurn);
  };

  return (
    <CockpitTextField
      cockpit={compact}
      select
      fullWidth
      size={desktop ? "small" : "medium"}
      label="Fork from"
      value={selectedKey}
      disabled={disabled}
      data-fork-point-picker
      slotProps={{
        select: { renderValue: renderLabel, onOpen: () => setOpen(true), onClose: () => setOpen(false) },
        inputLabel: { shrink: true },
      }}
      helperText={
        compact ? undefined : selectedTurn
          ? "Applies to Fork. Choose Whole conversation (latest) to replace this session."
          : sourceBusy
            ? "Source is running — choose a completed turn above to fork right now."
            : undefined
      }
      onChange={(event): void => onChange(event.target.value)}
    >
      <MenuItem value={LATEST_FORK_POINT_KEY}>
        <Stack sx={{ minWidth: 0, whiteSpace: "normal" }}>
          <span>Whole conversation (latest)</span>
          {sourceBusy && (
            <Typography variant="caption" color="text.secondary">
              Native fork waits for the current turn
            </Typography>
          )}
        </Stack>
      </MenuItem>
      {hasSynthetic && selectedTurn && (
        <MenuItem value={selectedTurn.itemKey}>
          <Stack sx={{ minWidth: 0, whiteSpace: "normal" }}>
            <span>{open ? formatTurnForkLabel(selectedTurn) : renderLabel()}</span>
          </Stack>
        </MenuItem>
      )}
      {newestFirst.map((turn) => {
        const isLatestCompleted = sourceBusy && turn.itemKey === newestCompletedKey;
        const subtitle = isLatestCompleted
          ? `Latest completed · fork now${turn.answerPreview ? ` · ${turn.answerPreview}` : ""}`
          : turn.answerPreview;
        return (
          <MenuItem key={turn.itemKey} value={turn.itemKey}>
            <Stack sx={{ minWidth: 0, whiteSpace: "normal" }}>
              <span>{formatTurnForkLabel(turn)}</span>
              {subtitle && (
                <Typography variant="caption" color="text.secondary" noWrap>
                  {subtitle}
                </Typography>
              )}
            </Stack>
          </MenuItem>
        );
      })}
    </CockpitTextField>
  );
});
