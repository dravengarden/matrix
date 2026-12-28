import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { resolveSessionAction } from "../../agentCommands";
import { notifyLineageChanged } from "../../ancestorHistory";
import { fetchSessionCacheMetrics, type SessionCacheMetricsResponse } from "../../cacheMetricsApi";
import {
  compactTooltip,
  recordedContextUsageAt,
  serverContextReading,
} from "../../contextUsageRecord";
import { importantHaptic } from "../../haptic";
import type { Status } from "../../protocol";
import type { SessionActionOwner } from "../../sessionActionWait";
import { useProviderCatalog } from "../../providerCatalog";
import { cancelTurn, currentSessions, notify, resetSession, submitPrompt } from "../../store";
import { useCompactionContext } from "../../useCompactionContext";
import { describeCacheImpact } from "../cacheImpactPolicy";
import { useDesktopSessionById, useDesktopTopBarTimeline } from "../useDesktopStoreControllers";
import { useDesktopCommandActions, type DesktopCommand } from "../commands/DesktopCommandProvider";
import { DESKTOP_SHORTCUTS } from "../commands/workspaceShortcuts";
import { useOptionalDesktopWorkspaceLayout } from "../DesktopWorkspaceController";
import { useOptionalStage } from "../tiling/stageContext";

type ActionKind = "compact" | "clear" | "stop";
const STOP_EVENT = "cowboy:desktop-prompt-stop-confirm";
const CLEAR_EVENT = "cowboy:desktop-prompt-clear-confirm";
const COMPACT_EVENT = "cowboy:desktop-prompt-compact-confirm";
export function requestPromptStop(sessionId: string): void {
  globalThis.dispatchEvent(new CustomEvent(STOP_EVENT, { detail: sessionId }));
}

export function requestPromptClear(sessionId: string): void {
  globalThis.dispatchEvent(new CustomEvent(CLEAR_EVENT, { detail: sessionId }));
}

export function requestPromptCompact(sessionId: string): void {
  globalThis.dispatchEvent(new CustomEvent(COMPACT_EVENT, { detail: sessionId }));
}

interface SessionActionAvailability {
  busy: boolean;
  compacting: boolean;
  hasCompact: boolean;
  hasClear: boolean;
}

type DockButton = Pick<HTMLButtonElement, "disabled" | "click">;

/** An absent reader target (null) is distinct from Prompt scope (undefined):
 * a missing or disabled dock control must never act on another session. */
export function buildPromptLifecycleCommands(
  { busy, compacting, hasCompact, hasClear }: SessionActionAvailability,
  setOpen: (action: ActionKind) => void,
  dockButton: (action: ActionKind) => DockButton | null | undefined,
): DesktopCommand[] {
  const available = (action: ActionKind, fallback: boolean) => {
    const button = dockButton(action);
    return button === undefined ? fallback : !!button && !button.disabled;
  };
  const run = (action: ActionKind) => {
    const button = dockButton(action);
    if (button === undefined) setOpen(action);
    else if (button && !button.disabled) button.click();
  };
  return [
    {
      id: "prompt.compact",
      title: "Compact Conversation",
      group: "Conversation",
      shortcut: DESKTOP_SHORTCUTS.compact,
      contexts: ["prompt", "conversation"],
      regions: ["prompt.composer", "conversation.transcript"],
      allowInEditor: true,
      when: () => available("compact", hasCompact && !compacting),
      run: () => run("compact"),
    },
    {
      id: "prompt.clear",
      title: "Clear Conversation",
      group: "Conversation",
      shortcut: DESKTOP_SHORTCUTS.clear,
      contexts: ["prompt", "conversation"],
      regions: ["prompt.composer", "conversation.transcript"],
      allowInEditor: true,
      when: () => available("clear", hasClear),
      run: () => run("clear"),
    },
    {
      id: "session.stop",
      title: "Stop Current Turn",
      group: "Global",
      shortcut: DESKTOP_SHORTCUTS.stop,
      allowInEditor: true,
      consumeWhenDisabled: true,
      when: () => available("stop", busy),
      run: () => run("stop"),
    },
  ];
}

/** Only the bound Prompt registers lifecycle chords. When a Conversation
 * owns focus, dispatch to that tile's dock, including a pinned Prompt's
 * non-bound readers. Outside the reader, Stop is still the Prompt's global
 * emergency chord (including standalone mode). */
function usePromptLifecycleCommands(
  registerCommands: boolean,
  { busy, compacting, hasCompact, hasClear }: SessionActionAvailability,
  setOpen: (action: ActionKind) => void,
) {
  const registry = useDesktopCommandActions();
  const workspace = useOptionalDesktopWorkspaceLayout();
  const stage = useOptionalStage();
  const live = useRef(stage);
  live.current = stage;
  const commands = useMemo(
    () =>
      buildPromptLifecycleCommands(
        { busy, compacting, hasCompact, hasClear },
        setOpen,
        (action) => {
          const current = live.current;
          if (!current || workspace?.focusedRegion !== "conversation.transcript") return undefined;
          return document.querySelector<HTMLButtonElement>(
            `[data-desktop-stage-pane="${current.state.focusedPaneId}"] [data-dock-action="${action}"] button`,
          );
        },
      ),
    [busy, compacting, hasClear, hasCompact, workspace, setOpen],
  );
  useEffect(() => {
    if (!registerCommands) return;
    const cleanup = commands.map(registry.register);
    return () => cleanup.forEach((unregister) => unregister());
  }, [commands, registry, registerCommands]);
}

export function usePromptSessionActions(
  sessionId: string,
  status: Status,
  { registerCommands = true }: { registerCommands?: boolean } = {},
) {
  // Lifecycle actions depend on the exact signed catalog entry. Re-resolve
  // when that asynchronously loaded entry changes, not on the next turn.
  useProviderCatalog();
  const session = useDesktopSessionById(sessionId);
  const timeline = useDesktopTopBarTimeline(sessionId);
  const [request, setRequest] = useState<{ sessionId: string; action: ActionKind } | null>(null);
  const open = request?.sessionId === sessionId ? request.action : null;
  const setOpen = useCallback((action: ActionKind) => setRequest({ sessionId, action }), [sessionId]);
  const close = useCallback(() => setRequest((current) => current === request ? null : current), [request]);
  const [cache, setCache] = useState<{
    sessionId: string;
    data: SessionCacheMetricsResponse;
  } | null>(null);
  const resolve = (kind: "compact" | "clear") =>
    resolveSessionAction(
      kind,
      session?.provider ?? "",
      timeline.availableCommands,
      session?.provider_version,
      session?.provider_generation_digest,
      session?.next_compact,
    );
  const compact = resolve("compact");
  const clear = resolve("clear");
  const hasCompact = compact !== null;
  const hasClear = clear !== null;
  const busy = status === "busy";
  const stop = useMemo(() => ({
    busy,
    open: () => {
      if (busy) setOpen("stop");
    },
  }), [busy, setOpen]);
  const compacting = busy && timeline.compactingTail;
  const context = useCompactionContext({
    sessionId,
    status,
    ...serverContextReading(session),
    completionSeq: timeline.completionSeq,
  });
  useEffect(() => {
    if (!open || open === "stop") return;
    const controller = new AbortController();
    void fetchSessionCacheMetrics(sessionId, 5, controller.signal)
      .then((data) => {
        if (!controller.signal.aborted) setCache({ sessionId, data });
      })
      .catch(() => undefined);
    return () => controller.abort();
  }, [open, sessionId]);
  useEffect(() => {
    if ((request && request.sessionId !== sessionId) || (!busy && open === "stop")) close();
  }, [busy, close, open, request, sessionId]);
  // The bound Prompt is the sole receiver of its confirmation requests.
  // A split reader opens its own local confirmation directly, so a request
  // sent to the Prompt cannot open a second modal in a bound reader.
  useEffect(() => {
    if (!registerCommands) return;
    const stop = (event: Event) => {
      if ((event as CustomEvent<string>).detail === sessionId && busy) setOpen("stop");
    };
    const clear = (event: Event) => {
      if ((event as CustomEvent<string>).detail === sessionId && hasClear) setOpen("clear");
    };
    const compact = (event: Event) => {
      if ((event as CustomEvent<string>).detail === sessionId && hasCompact && !compacting)
        setOpen("compact");
    };
    globalThis.addEventListener(COMPACT_EVENT, compact);
    globalThis.addEventListener(STOP_EVENT, stop);
    globalThis.addEventListener(CLEAR_EVENT, clear);
    return () => {
      globalThis.removeEventListener(STOP_EVENT, stop);
      globalThis.removeEventListener(CLEAR_EVENT, clear);
      globalThis.removeEventListener(COMPACT_EVENT, compact);
    };
  }, [busy, hasClear, hasCompact, compacting, sessionId, registerCommands, setOpen]);
  usePromptLifecycleCommands(registerCommands, { busy, compacting, hasCompact, hasClear }, setOpen);
  const confirm = async (owner?: SessionActionOwner): Promise<void> => {
    const action = open;
    const current = currentSessions().find((entry) => entry.id === sessionId);
    if (action !== "clear" || !current || current.system || current.closing || current.trashed_at_ms) close();
    if (!action || !current || current.system || current.closing || current.trashed_at_ms) return;
    if (action === "stop") {
      if (current.status === "busy") {
        importantHaptic();
        cancelTurn(sessionId);
      }
    } else if (action === "clear" && clear) {
      try {
        await resetSession(sessionId, owner);
        notifyLineageChanged(sessionId);
      } catch (error) {
        notify(error instanceof Error ? error.message : "Could not clear the conversation.");
      } finally {
        close();
      }
    } else if (action === "clear") {
      close();
    } else if (action === "compact" && compact?.command) {
      context.beginRefresh();
      void submitPrompt(sessionId, compact.command, []).catch((error: Error) => {
        context.cancelRefresh();
        notify(error.message);
      });
    }
  };
  return {
    actions: {
      ...(hasCompact && {
        compact: {
          used: context.used,
          size: context.size,
          stale: context.stale,
          running: compacting,
          title: context.refreshing
            ? "Updating context usage…"
            : compactTooltip(context, recordedContextUsageAt(session)),
          open: () => setOpen("compact"),
        },
      }),
      ...(hasClear && { clear: { open: () => setOpen("clear") } }),
      stop,
    },
    confirmation: {
      open,
      close,
      confirm,
      sessionId,
      compact,
      clear,
      busy,
      cache: describeCacheImpact(cache?.sessionId === sessionId ? cache.data : null),
      used: context.used,
      size: context.size,
      stale: context.stale,
    },
  };
}
