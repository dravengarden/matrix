import { apiFetchJson } from "./api/httpClient";
import { useEffect, useRef, useState } from "react";
import { fetchSessionMaintenanceRaw, updateMachineMaintenanceRaw } from "./api/sessionApi";
import { expectHttpOk } from "./httpResponse";
import type { MachineResourceSummary } from "./machineResources";
import { lowPriorityInterval } from "./network/bandwidth";

export interface MaintenancePolicy {
  memory_reclaim: boolean;
  /** Left out while nobody chose, by a service that also names the rest. */
  reclaim_on_capacity?: boolean;
  auto_update_idle_sessions: boolean;
  /** How long a session rests before it gives its place. */
  reclaim_rest_ms?: number;
}

export type MaintenanceSwitch = Exclude<keyof MaintenancePolicy, "reclaim_rest_ms">;

export interface CrashedWorker {
  id: string;
  title: string;
  provider: string;
  account: "default" | "named";
  worker_epoch: string;
  worker_pid?: number | null;
  generation: string;
  attached_for_ms: number;
  /** No detach signal exists: the worker may already be gone. */
  may_be_stale: boolean;
}

export interface MaintenanceMachine {
  machine: MachineResourceSummary;
  can_configure: boolean;
  policy: MaintenancePolicy;
  sessions: number;
  working: number;
  warm: number;
  sleeping: number;
  starting: number;
  updating: number;
  waiting: { id: string; title: string; reason: string; paused: boolean }[];
  /** Crashed sessions whose worker is still attached (detection only). */
  crashed_workers?: CrashedWorker[];
}

export function useSessionMaintenanceController() {
  const [rows, setRows] = useState<MaintenanceMachine[]>([]);
  const [loaded, setLoaded] = useState(false);
  const [error, setError] = useState<string>();
  const [pending, setPending] = useState<string>();
  const [now, setNow] = useState(Date.now);
  const revision = useRef(0);

  useEffect(() => {
    const controller = new AbortController();
    let loading = false;
    const load = async (): Promise<void> => {
      if (loading) return;
      loading = true;
      setNow(Date.now());
      const observed = revision.current;
      try {
        const response = await fetchSessionMaintenanceRaw(controller.signal);
        await expectHttpOk(response, "Could not load automatic maintenance");
        const next = (await apiFetchJson(response)) as MaintenanceMachine[];
        if (!controller.signal.aborted && observed === revision.current) {
          setRows(next);
          setLoaded(true);
          setNow(Date.now());
          setError(undefined);
        }
      } catch (cause) {
        if (!controller.signal.aborted) setError(String(cause));
      } finally {
        loading = false;
      }
    };
    void load();
    const stop = lowPriorityInterval(() => {
      void load();
    }, 15_000);
    return () => {
      controller.abort();
      stop();
    };
  }, []);

  const update = async (
    row: MaintenanceMachine,
    key: MaintenanceSwitch,
    value: boolean | null,
  ): Promise<void> => {
    setPending(row.machine.id);
    revision.current += 1;
    try {
      const response = await updateMachineMaintenanceRaw(row.machine.id, { [key]: value });
      await expectHttpOk(response, "Could not save automatic maintenance");
      const policy = (await apiFetchJson(response)) as MaintenancePolicy;
      revision.current += 1;
      setRows((previous) =>
        previous.map((item) => (item.machine.id === row.machine.id ? { ...item, policy } : item)),
      );
      setError(undefined);
    } catch (cause) {
      setError(String(cause));
    } finally {
      setPending(undefined);
    }
  };

  return { rows, loaded, error, pending, now, update };
}
