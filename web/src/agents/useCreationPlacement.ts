import { useEffect, useState } from "react";
import { apiFetch, apiFetchJson } from "../api/httpClient";
import type { useCardAccess } from "../useCardAccess";
import { productSyncPrincipal } from "../productSyncIdentity";
import { productSessionSignal } from "../productSessionEnd";
import type { useProjectPlacement } from "../useProjectPlacement";
import { agentProvider, refreshAgents, type useAgentChoice } from "./useAgents";

export type Preview = {
  ready: boolean;
  reason?: string;
  machine_id?: string;
  runtime_machine_id?: string;
  agent_id?: string;
  agent_revision?: number;
  cwd?: string;
};
type Placement = ReturnType<typeof useProjectPlacement>;
export function useCreationPlacement(
  open: boolean,
  folder: string,
  source: Placement,
  choice: ReturnType<typeof useAgentChoice>,
  access: ReturnType<typeof useCardAccess>,
) {
  const owner = productSyncPrincipal() ?? "";
  const [epoch, update] = useState(0);
  const [answer, set] = useState<{ key: string; value: Preview }>();
  const agent = choice.agent;
  const active = open && access?.mode === "ready";
  const request =
    active && choice.selection && agent && source.project
      ? JSON.stringify({
          ...choice.selection,
          agent_id: agent.id,
          agent_revision: agent.revision,
          machine_id: source.machineId,
          cwd: source.project.projectId,
          folder_id: folder || undefined,
          origin: "web",
        })
      : "";
  const key = JSON.stringify([owner, request, epoch]);
  useEffect(() => {
    if (!request) {
      set(undefined);
      return;
    }
    const c = new AbortController();
    const signal = AbortSignal.any([c.signal, productSessionSignal()]);
    void apiFetch("/api/agents/placement", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: request,
      signal,
    })
      .then(async (response) => {
        if (!response.ok) throw new Error("Placement unavailable");
        const value = await apiFetchJson<Preview>(response);
        if (!signal.aborted) set({ key, value });
      })
      .catch(() => {
        if (!signal.aborted) set({ key, value: { ready: false, reason: "Placement unavailable" } });
      });
    return () => c.abort();
  }, [request, key]);
  useEffect(() => {
    if (!open) return;
    const reload = () => update((n) => n + 1);
    globalThis.addEventListener("online", reload);
    globalThis.addEventListener("focus", reload);
    return () => {
      globalThis.removeEventListener("online", reload);
      globalThis.removeEventListener("focus", reload);
    };
  }, [open]);
  const retry = () => {
    refreshAgents();
    update((n) => n + 1);
  };
  const preview = answer?.key === key ? answer.value : undefined;
  const stale =
    preview?.ready &&
    (preview.agent_revision !== agent?.revision ||
      preview.agent_id !== agent?.id ||
      preview.machine_id !== source.machineId ||
      preview.cwd !== source.project?.projectId);
  const runtime = preview?.runtime_machine_id ?? "";
  const legacy = access?.mode === "legacy" || !open;
  const placement = legacy
    ? source
    : {
        ...source,
        derived: true,
        preview: stale ? { ready: false, reason: "Agent or Workspace changed" } : preview,
        retry,
        agentInstallation: () => undefined,
        installation: undefined,
        installations: [],
        runtimeMachineId: runtime,
        separate: runtime !== source.machineId,
        ready: Boolean(active && !stale && preview?.ready && runtime),
        loading: !access || Boolean(request && !preview),
        error:
          access?.mode === "denied"
            ? "Cannot access Agent placement"
            : // Undefined agents are still loading, not missing.
              active && choice.legacy
              ? "Choose an available Agent in Settings."
              : "",
      };
  return {
    placement,
    retry,
    derived: active,
    provider: legacy ? (source.installation?.provider ?? "") : agent ? agentProvider(agent) : "",
  };
}
