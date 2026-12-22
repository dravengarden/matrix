import { useCallback, useEffect, useState } from "react";
import {
  fetchSessionSupervisor,
  saveSessionSupervisorOptIn,
  type SessionSupervisorView,
} from "../api/sessionSupervisorApi";
import { lowPriorityInterval } from "../network/bandwidth";
import type { SupervisorNoticeData, SupervisorToggleState } from "./format";

const POLL_MS = 30_000;
const SUPERVISOR_CHANGED_EVENT = "matrix:session-supervisor-changed";

interface ChangedDetail {
  sessionId: string;
  view: SessionSupervisorView;
}

function broadcastChange(sessionId: string, view: SessionSupervisorView): void {
  if (typeof window === "undefined") return;
  window.dispatchEvent(
    new CustomEvent<ChangedDetail>(SUPERVISOR_CHANGED_EVENT, {
      detail: { sessionId, view },
    }),
  );
}

export interface SessionSupervisorController {
  readonly loaded: boolean;
  readonly saving: boolean;
  readonly error: string;
  readonly toggleState: SupervisorToggleState | null;
  readonly notice: SupervisorNoticeData | null;
  readonly setEnabled: (enabled: boolean) => void;
}

export function useSessionSupervisorController(
  sessionId: string,
  poll = false,
): SessionSupervisorController {
  const [view, setView] = useState<SessionSupervisorView | null>(null);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState("");

  useEffect(() => {
    setView(null);
    setError("");
    const controller = new AbortController();
    const load = (): void => {
      if (typeof document !== "undefined" && document.visibilityState === "hidden") return;
      void fetchSessionSupervisor(sessionId, controller.signal)
        .then((next) => {
          if (!controller.signal.aborted) setView(next);
        })
        .catch((cause: unknown) => {
          if (!controller.signal.aborted && cause instanceof Error) {
            setView((current) => current);
          }
        });
    };
    load();
    const stopPoll = poll ? lowPriorityInterval(load, POLL_MS) : undefined;
    const onChanged = (event: Event): void => {
      const detail = (event as CustomEvent<ChangedDetail>).detail;
      if (detail?.sessionId === sessionId) {
        setView(detail.view);
      }
    };
    if (typeof window !== "undefined") {
      window.addEventListener(SUPERVISOR_CHANGED_EVENT, onChanged);
    }
    return (): void => {
      controller.abort();
      stopPoll?.();
      if (typeof window !== "undefined") {
        window.removeEventListener(SUPERVISOR_CHANGED_EVENT, onChanged);
      }
    };
  }, [sessionId, poll]);

  const setEnabled = useCallback(
    (enabled: boolean): void => {
      setSaving(true);
      setError("");
      void saveSessionSupervisorOptIn(sessionId, enabled)
        .then((next) => {
          setView(next);
          broadcastChange(sessionId, next);
        })
        .catch((cause: unknown) => {
          setError(cause instanceof Error ? cause.message : "Could not update supervisor.");
        })
        .finally(() => {
          setSaving(false);
        });
    },
    [sessionId],
  );

  const toggleState: SupervisorToggleState | null = view
    ? {
        globalEnabled: view.global_enabled,
        enabled: view.enabled,
        eligible: view.eligible,
        status: view.status,
        packAvailable: view.pack_available,
      }
    : null;

  return {
    loaded: view !== null,
    saving,
    error,
    toggleState,
    notice: view?.notice ?? null,
    setEnabled,
  };
}
