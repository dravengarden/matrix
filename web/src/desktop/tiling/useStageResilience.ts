import { createContext, useContext, useState, useRef, useMemo } from "react";
import { useComposerQueue } from "../../composer/useComposerDraftController";
import { markDesktopUpdateSwapping } from "../../app/AppWorkspacePrimitives";
import type { ClientUpdateMode } from "../../clientUpdatePreferences";
import {
  discardQueued,
  heldDeliveryDetails,
  notify,
  retryQueued,
  retrySyncNow,
  saveHeldDeliveryAsDraft,
  useHeldDeliveries,
  useSyncStatus,
} from "../../store";
import type { SettingsTab, ProviderSettingsTarget } from "../../SettingsShell";
import { openSessionSettings } from "../../sessionSettingsOpen";
import { useDesktopAccountRecoveryController } from "../shell/useDesktopAccountRecoveryController";
import { useDesktopWebUpdateController } from "../shell/useDesktopWebUpdateController";
import {
  resolveShellAction,
  type ShellActionInputs,
  type ShellActionKey,
} from "../shell/shellActionBindings";
import { useDesktopStage } from "./stageContext";
import { useDesktopAttention } from "../attention";
import { useDesktopLeaderOptional } from "../commands/leaderContext";
import { isKeyOwnedElsewhere } from "../commands/desktopKeyOwnership";

export const UpdateStatusContext = createContext<ReturnType<typeof useDesktopWebUpdateController>>(undefined);
export const ShellActionContext = createContext<ShellActionInputs>({});
export function useShellActions() {
  return useContext(ShellActionContext);
}

export function useStageResilience(
  updateSettings: { mode: ClientUpdateMode; countdownSecs: number },
  openSettings: (tab: SettingsTab, section?: undefined, target?: ProviderSettingsTarget) => void,
) {
  const stage = useDesktopStage();
  const session = stage.prompt.bound
    ? stage.sessions.get(stage.prompt.bound.sessionId)
    : stage.prompt.state.pinned
      ? undefined
      : stage.root;
  const update = useDesktopWebUpdateController({
    automatic: updateSettings.mode === "automatic",
    countdownSecs: updateSettings.countdownSecs,
    beforeReload: markDesktopUpdateSwapping,
  });
  const account = useDesktopAccountRecoveryController(
    session?.id ?? "",
    session?.provider ?? "",
    () => openSettings("settings"),
    () => {
      if (session) openSessionSettings("agent", session.id);
    },
  );
  const sync = useSyncStatus();
  const actions = useResilienceSnapshot(account, update, sync.phase, session?.id);
  return useMemo(() => ({ actions, update }), [actions, update]);
}

// The lower-level controllers recreate their presentation wrappers. The
// shell publishes only visible facts and stable actions, not those wrappers.
function useResilienceSnapshot(
  account: ReturnType<typeof useDesktopAccountRecoveryController>,
  update: ReturnType<typeof useDesktopWebUpdateController>,
  phase: ReturnType<typeof useSyncStatus>["phase"],
  sessionId: string | undefined,
): ShellActionInputs {
  const latest = useRef({ account, update, sessionId });
  latest.current = { account, update, sessionId };
  const recovery = account.account?.recovery;
  const uncertain = account.uncertain;
  const updateValue = useMemo(
    () =>
      update && {
        phase: update.phase,
        version: update.version,
        ...(update.requested !== undefined ? { requested: update.requested } : {}),
        ...(update.paused !== undefined ? { paused: update.paused } : {}),
        reload: () => {
          if (latest.current.update?.version === update.version) latest.current.update.reload();
        },
        ...(update.pause
          ? {
              pause: () => {
                if (latest.current.update?.version === update.version)
                  latest.current.update.pause?.();
              },
            }
          : {}),
      },
    [
      update?.phase,
      update?.version,
      update?.requested,
      update?.paused,
      Boolean(update?.pause),
    ],
  );
  const accountValue = useMemo(() => {
    if (!recovery) return undefined;
    const current = () => {
      const next = latest.current.account.account?.recovery;
      return latest.current.sessionId === sessionId &&
        next?.kind === recovery.kind &&
        next.account === recovery.account &&
        next.detail === recovery.detail
        ? next
        : undefined;
    };
    return {
      recovery: {
        ...recovery,
        ...(recovery.manage ? { manage: () => current()?.manage?.() } : {}),
        ...(recovery.refresh ? { refresh: () => current()?.refresh?.() } : {}),
        ...(recovery.acknowledge ? { acknowledge: () => current()?.acknowledge?.() } : {}),
      },
    };
  }, [
    sessionId,
    recovery?.kind,
    recovery?.account,
    recovery?.detail,
    recovery?.mark,
    Boolean(recovery?.manage),
    Boolean(recovery?.refresh),
    Boolean(recovery?.acknowledge),
  ]);
  const uncertainValue = useMemo(
    () =>
      uncertain && {
        ...uncertain,
        dismiss: () => latest.current.account.uncertain?.dismiss(),
        confirm: (effect: typeof uncertain.captured) =>
          latest.current.account.uncertain?.confirm(effect),
      },
    [
      uncertain?.captured,
      uncertain?.current?.session,
      uncertain?.current?.method,
      uncertain?.current?.sequence,
      uncertain?.saving,
      uncertain?.error,
    ],
  );
  return useMemo(
    () => ({
      ...(accountValue ? { account: accountValue } : {}),
      ...(uncertainValue ? { uncertain: uncertainValue } : {}),
      ...(updateValue ? { update: { update: updateValue } } : {}),
      ...(phase !== "live" && phase !== "fenced" ? { retrySync: retrySyncNow } : {}),
      fenced: phase === "fenced",
    }),
    [accountValue, uncertainValue, updateValue, phase],
  );
}

/** One row owns its own delivery actions. No actions are inferred from the
 * current top-level session; confirm against the exact originating cmid. */
export function useHeldPromptRows(sessionId: string) {
  const held = useHeldDeliveries();
  const queue = useComposerQueue(sessionId);
  const [discard, setDiscard] = useState<string | null>(null);
  const rows = held.sessions.some((session) => session.id === sessionId)
    ? heldDeliveryDetails(sessionId).filter(
        (row) =>
          (row.canSaveDraft || row.currentTurn) &&
          !queue.some(
            (item) =>
              item.status === "failed" &&
              !item.currentTurn &&
              (item.id === row.id || item.id === `opt-${row.id}` || item.cmid === row.id),
          ),
      )
    : [];
  const live = (id: string) => heldDeliveryDetails(sessionId).some((row) => row.id === id);
  const act = (operation: Promise<void>) => {
    void operation.catch((error) => notify(String(error), "warning"));
  };
  return {
    rows,
    discard,
    retry: (id: string) => {
      if (live(id)) retryQueued(sessionId, id);
    },
    returnToDraft: (id: string) => {
      if (live(id)) act(saveHeldDeliveryAsDraft(sessionId, id));
    },
    askDiscard: (id: string) => {
      if (live(id)) setDiscard(id);
    },
    cancelDiscard: () => setDiscard(null),
    confirmDiscard: () => {
      if (discard && live(discard)) act(discardQueued(sessionId, discard));
      setDiscard(null);
    },
  };
}

export function runShellAction(
  input: ShellActionInputs,
  key: ShellActionKey,
  fallback: () => void,
) {
  const result = resolveShellAction(input, key);
  if (result.owned) result.action?.();
  else fallback();
}

/** Only the visible work area owns the countdown's bare Escape, and only
 * while Peek is not using it. Use the hub's explicit regional claim rather
 * than register a second app-level Escape or a window event handler. */
export function useUpdatePauseKeys(input: ShellActionInputs) {
  const owner = useRef<HTMLDivElement>(null);
  const attention = useDesktopAttention();
  const leader = useDesktopLeaderOptional();
  const active =
    input.update?.update.phase === "countdown" &&
    !!input.update.update.pause &&
    !input.uncertain &&
    !attention?.partition.peek &&
    !leader?.armed;
  return {
    ref: owner,
    "data-desktop-claims": active ? "Esc" : undefined,
    onKeyDownCapture: (event: React.KeyboardEvent<HTMLDivElement>) => {
      if (
        !active ||
        event.key !== "Escape" ||
        event.shiftKey ||
        event.metaKey ||
        event.ctrlKey ||
        event.altKey ||
        event.defaultPrevented ||
        isKeyOwnedElsewhere(event.nativeEvent, { owner: owner.current, appLevelKey: "Esc" })
      )
        return;
      const resolved = resolveShellAction(input, "Esc");
      if (!resolved.owned) return;
      event.preventDefault();
      event.stopPropagation();
      resolved.action?.();
    },
  };
}
