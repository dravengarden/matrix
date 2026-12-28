import { useEffect, useState } from "react";
import { heldReason, newServiceOnly } from "./serviceFunctions";

interface Turn {
  read_ms: number;
  total: number;
  context_size?: number;
  input?: number;
  output?: number;
  cached?: number;
  reasoning?: number;
}
interface Settings {
  about: string;
  capacity: { label: string; machine: string; maximum: number; holders: string[] }[];
  machines: {
    machine: string;
    connected: boolean;
    since_ms: number;
    version?: string;
    maximum?: number;
    used: number;
  }[];
  providers: ProviderRow[];
  usage: { label: string; turn?: Turn }[];
}

type Read = <K extends keyof Settings>(key: K, signal: AbortSignal) => Promise<Settings[K]>;

// The adapter decodes the wire format. A cut clears the display and never
// replays a command. Only these local service reads refresh while visible.
export function useServiceSettings<K extends keyof Settings>(key: K) {
  const enabled = newServiceOnly() && !heldReason(`settings.${key}`);
  const [data, setData] = useState<Settings[K] | null>();
  useEffect(() => {
    const read = (globalThis as { matrixSettings?: Read }).matrixSettings;
    if (!enabled || !read) return;
    const controller = new AbortController();
    const { signal } = controller;
    let timer: number;
    let reading = false;
    async function refresh() {
      if (signal.aborted || document.hidden || reading) return;
      reading = true;
      try {
        const value = await read?.(key, AbortSignal.any([signal, AbortSignal.timeout(15000)]));
        if (!signal.aborted) setData(value);
      } catch {
        if (!signal.aborted) setData(null);
      }
      reading = false;
      if (!signal.aborted) timer = window.setTimeout(refresh, 15000);
    }
    const visible = () => {
      window.clearTimeout(timer);
      void refresh();
    };
    document.addEventListener("visibilitychange", visible);
    window.addEventListener("matrix-settings-change", visible);
    void refresh();
    return () => {
      controller.abort();
      window.clearTimeout(timer);
      document.removeEventListener("visibilitychange", visible);
      window.removeEventListener("matrix-settings-change", visible);
    };
  }, [key, enabled]);
  return enabled ? data : undefined;
}

export function useWorkerUsage() {
  return useServiceSettings("usage")?.flatMap(({ label, turn }) =>
    turn
      ? [
          {
            id: label,
            accountName: label,
            tooltipName: `Codex · ${label} · ${turn.context_size === undefined ? "Last turn" : "Context"} at ${new Date(turn.read_ms).toLocaleString()}`,
            balance:
              turn.context_size === undefined
                ? `${turn.total.toLocaleString()} tokens`
                : `${turn.total.toLocaleString()} / ${turn.context_size.toLocaleString()} context`,
          },
        ]
      : [],
  );
}

export interface ProviderRow {
  label: string;
  provider: string;
  primary: boolean;
  signed_in: boolean;
  generation: number;
  pending: boolean;
  uncertain: boolean;
  can_login: boolean;
  can_logout: boolean;
  holds: string[];
  /** What a person may lift after looking at the account. */
  release?: { id: string; reason: string }[];
}
