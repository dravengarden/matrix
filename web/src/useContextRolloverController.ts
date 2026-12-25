import { apiFetchJson } from "./api/httpClient";
import { useStoreSelector } from "./store";
import { useCallback, useEffect, useState } from "react";
import { PREFERENCES_CHANGED } from "./aboutPreferences";
import {
  fetchCacheProtectionRaw,
  fetchContextRolloverRaw,
  saveContextRolloverRaw,
  triggerCacheProtectionRaw,
} from "./api/sessionApi";
import type { DeepseekCacheProtectionStatus } from "./ComposerSheet";
import { formatIdleMinutesLabel } from "./contextRolloverPreferences";
import { expectHttpOk } from "./httpResponse";
import { useSettledState } from "./settledState";

export interface ColdResumeEstimate {
  likely_cold: boolean;
  threshold_minutes: number | null;
  context_tokens: number;
  context_stale: boolean;
}

export type RenewalBlocker =
  | "fork"
  | "background"
  | "live_worker"
  | "no_preset"
  | "disabled"
  | "ineligible";

/** `GET /api/sessions/{id}/context-rollover` (src/context_rollover.rs). */
export interface ContextRolloverView {
  policy: {
    enabled: boolean;
    session_override: boolean | null;
    idle_minutes: number | null;
    min_context_tokens: number;
  };
  context_used: number;
  idle_ms: number | null;
  due: boolean;
  dormant?: boolean;
  pending_work?: boolean;
  keepalive_handoff_supported?: boolean;
  recommended_idle_minutes?: number | null;
  policy_restricted?: boolean;
  restriction?: string | null;
  cold_resume_estimate?: ColdResumeEstimate | null;
  renewal_blocked_by?: RenewalBlocker | null;
}

export interface ContextRolloverCaptionContext {
  dormant?: boolean | undefined;
  pendingWork?: boolean | undefined;
  keepaliveStatus?: DeepseekCacheProtectionStatus | null | undefined;
  handoffSupported?: boolean | undefined;
}

function contextRolloverUrl(sessionId: string): string {
  return `/api/sessions/${encodeURIComponent(sessionId)}/context-rollover`;
}

export function coldResumeWarningCaption(view: ContextRolloverView): string | null {
  const estimate = view.cold_resume_estimate;
  if (!estimate?.likely_cold || view.due) return null;
  const prefix = `Cache likely cold (~${Math.round(estimate.context_tokens / 1_000)}k tokens): `;
  switch (view.renewal_blocked_by) {
    case "disabled":
      return (
        prefix +
        "automatic renewal is off, so your next message will re-send the full context uncached."
      );
    case "no_preset":
      return (
        prefix +
        "automatic renewal has no idle preset for this Provider (enable in Settings → Agent to avoid cold re-sends)."
      );
    case "fork":
      return (
        prefix +
        "native forks keep inherited history in the native thread, so the next message will resume uncached."
      );
    case "background":
      return prefix + "active background tasks are blocking automatic renewal.";
    case "live_worker":
      return prefix + "the active worker cannot hibernate yet, so automatic renewal is waiting.";
    default:
      return (
        prefix +
        "automatic renewal is unavailable, so the next message may re-send the context uncached."
      );
  }
}

export function contextRolloverCaption(
  view: ContextRolloverView,
  context?: ContextRolloverCaptionContext,
): string {
  if (view.policy_restricted) {
    return view.restriction ?? "Automatic context renewal is disabled for this session.";
  }
  if (view.policy.idle_minutes === null) {
    if (typeof view.recommended_idle_minutes === "number" && view.recommended_idle_minutes > 0) {
      return `Off for this Provider (${formatIdleMinutesLabel(view.recommended_idle_minutes)} preset available in Settings → Agent).`;
    }
    return "Off for this Provider (configure in Settings → Agent).";
  }
  if (view.due) {
    const keepaliveStatus = context?.keepaliveStatus ?? null;
    if (keepaliveStatus?.state === "protected") {
      return "Gateway keepalive is active; idle renewal waits until keepalive expires or is revoked.";
    }
    const dormant = context?.dormant ?? view.dormant;
    const pendingWork = context?.pendingWork ?? view.pending_work;
    const handoffSupported = context?.handoffSupported ?? view.keepalive_handoff_supported;
    if (dormant === false) {
      if (keepaliveStatus?.configuredEnabled === true && handoffSupported === false) {
        return "The prompt cache window has expired, but this Machine predates automatic keepalive handoff: hibernate or Clear to start a fresh context.";
      }
      if (pendingWork === true) {
        return "The prompt cache window has expired, but queued or background work is blocking hibernation; renewal runs once idle and dormant.";
      }
      return "The prompt cache window has expired; your next message starts a fresh context once this session hibernates.";
    }
    if (dormant === true) {
      return "The prompt cache has expired: your next message starts a fresh context and reads earlier history on demand.";
    }
    return "The prompt cache window has expired: once dormant, your next message starts a fresh context and reads earlier history on demand.";
  }
  const idle = formatIdleMinutesLabel(view.policy.idle_minutes);
  const tokens = `${Math.round(view.policy.min_context_tokens / 1_000)}k`;
  return view.policy.enabled
    ? `After ${idle} idle, when the context holds ${tokens}+ tokens, the next message starts a fresh context instead of re-sending it uncached.`
    : "Off: after the prompt cache expires, the next message re-sends the whole context uncached.";
}

export function useContextRolloverController(
  sessionId: string,
  onPolicyChange?: (() => void) | undefined,
) {
  const [view, setView] = useState<ContextRolloverView | null>(null);
  const [saving, setSaving] = useState(false);
  useEffect(() => {
    const controller = new AbortController();
    const refresh = (): void => {
      void fetchContextRolloverRaw(contextRolloverUrl(sessionId), controller.signal)
        .then(async (response) => {
          await expectHttpOk(response, "Could not load context renewal");
          setView((await apiFetchJson(response)) as ContextRolloverView);
        })
        .catch(() => {
          if (!controller.signal.aborted) setView(null);
        });
    };
    refresh();
    const onPrefsChanged = (event: Event): void => {
      const scopes = (event as CustomEvent<Record<string, number> | undefined>).detail;
      if (scopes && !scopes.context_rollover) return;
      refresh();
    };
    window.addEventListener(PREFERENCES_CHANGED, onPrefsChanged);
    const interval = globalThis.setInterval(refresh, 60_000);
    return (): void => {
      controller.abort();
      window.removeEventListener(PREFERENCES_CHANGED, onPrefsChanged);
      globalThis.clearInterval(interval);
    };
  }, [sessionId]);
  const save = useCallback(
    (enabled: boolean | null): void => {
      setSaving(true);
      void saveContextRolloverRaw(contextRolloverUrl(sessionId), enabled)
        .then(async (response) => {
          await expectHttpOk(response, "Could not save context renewal");
          setView((await apiFetchJson(response)) as ContextRolloverView);
          onPolicyChange?.();
        })
        .catch(() => {})
        .finally(() => setSaving(false));
    },
    [sessionId, onPolicyChange],
  );
  return { view, saving, save };
}

/** Poll the DeepSeek cache keepalive status while it applies to the session.
 *  Keyed by `sessionId` so switching sessions never exposes the prior session's status. */
export function useCacheProtectionStatus(
  visible: boolean,
  sessionId: string,
): {
  cacheProtection: DeepseekCacheProtectionStatus | null;
  cacheProtectionUnavailable: boolean;
  refreshCacheProtection: () => void;
} {
  const [entry, setEntry] = useSettledState<{
    sessionId: string;
    data: DeepseekCacheProtectionStatus | null;
    unavailable: boolean;
  } | null>(null);
  const [nonce, setNonce] = useState(0);
  const refreshCacheProtection = useCallback(() => {
    setNonce((n) => n + 1);
  }, []);
  useEffect(() => {
    if (!visible) {
      setEntry(null);
      return;
    }
    const controller = new AbortController();
    const refresh = (): void => {
      void fetchCacheProtectionRaw(sessionId, controller.signal)
        .then(async (response) => {
          await expectHttpOk(response, "Could not load cache protection status");
          const value = (await apiFetchJson(response)) as DeepseekCacheProtectionStatus;
          if (!["protected", "inactive", "disabled"].includes(value.state)) {
            throw new Error("invalid cache status");
          }
          if (!controller.signal.aborted) {
            setEntry({ sessionId, data: value, unavailable: false });
          }
        })
        .catch(() => {
          if (!controller.signal.aborted) {
            setEntry({ sessionId, data: null, unavailable: true });
          }
        });
    };
    refresh();
    const interval = globalThis.setInterval(refresh, 60_000);
    return (): void => {
      controller.abort();
      globalThis.clearInterval(interval);
    };
  }, [visible, sessionId, nonce]);
  const current = entry && entry.sessionId === sessionId ? entry : null;
  return {
    cacheProtection: current?.data ?? null,
    cacheProtectionUnavailable: current?.unavailable ?? false,
    refreshCacheProtection,
  };
}

export function useCacheProtectionDisable(sessionId: string, onDisabled?: () => void) {
  const [busyFor, setBusyFor] = useState<string | null>(null);
  const [errFor, setErrFor] = useState<{ sessionId: string; message: string } | null>(null);
  const disabling = busyFor === sessionId;
  const error = errFor?.sessionId === sessionId ? errFor.message : null;
  const revoke = (): void => {
    const targetId = sessionId;
    setBusyFor(targetId);
    setErrFor(null);
    void triggerCacheProtectionRaw(targetId)
      .then(async (response) => {
        await expectHttpOk(response, "Could not revoke gateway keepalive");
        onDisabled?.();
      })
      .catch((cause) => {
        setErrFor({
          sessionId: targetId,
          message:
            cause instanceof Error ? cause.message : "Gateway keepalive revocation failed; retry.",
        });
      })
      .finally(() => {
        setBusyFor((cur) => (cur === targetId ? null : cur));
      });
  };
  return { disabling, error, revoke };
}

export function useContextRolloverConnected(): boolean {
  return useStoreSelector((state) => state.connected);
}
