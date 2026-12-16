import { useEffect, useRef, useState } from "react";
import { productSessionSignal } from "../productSessionEnd";
import { productSyncPrincipal } from "../productSyncIdentity";
import { readMatrixSkills, SkillWriteError, writeMatrixSkills } from "./cowboySkillsApi";
import {
  type SkillDirectory,
  type SkillConfigs,
  type SkillWrite,
  skillWrite,
} from "./cowboySkillsModel";

// Keep unresolved writes across settings navigation, keyed by owner and dataset.
const pendingWrites = new Map<string, SkillWrite>();

export function useMatrixSkills() {
  const [data, setData] = useState<SkillDirectory>();
  const [pending, setPending] = useState<SkillWrite>();
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const active = useRef(false);
  const writing = useRef(false);
  const principal = productSyncPrincipal();
  const cacheKey = (dataset: string) => JSON.stringify([principal, dataset]);
  const load = async () => {
    const signal = productSessionSignal();
    try {
      const next = await readMatrixSkills(signal);
      if (active.current && !signal.aborted) {
        setData(next);
        setPending(pendingWrites.get(cacheKey(next.dataset)));
      }
    } catch (cause) {
      if (active.current && !signal.aborted) setError(String(cause));
    }
  };
  useEffect(() => {
    active.current = true;
    setData(undefined);
    setPending(undefined);
    void load();
    return () => {
      active.current = false;
    };
  }, [principal]);
  const save = async (changes: Partial<SkillConfigs>) => {
    if (!data || writing.current || productSessionSignal().aborted) return;
    const input = pending ?? skillWrite(data, changes);
    if (input.dataset !== data.dataset) return;
    const signal = productSessionSignal();
    writing.current = true;
    setBusy(true);
    setPending(input);
    pendingWrites.set(cacheKey(input.dataset), input);
    setError("");
    try {
      await writeMatrixSkills(input, signal);
      pendingWrites.delete(cacheKey(input.dataset));
      if (!active.current || signal.aborted) return;
      setPending(undefined);
      await load();
    } catch (cause) {
      if (cause instanceof SkillWriteError && !cause.uncertain)
        pendingWrites.delete(cacheKey(input.dataset));
      if (!active.current || signal.aborted) return;
      const code = cause instanceof Error ? cause.message : String(cause);
      if (code === "dataset_changed" || code === "revision_conflict") {
        pendingWrites.delete(cacheKey(input.dataset));
        setPending(undefined);
        if (code === "dataset_changed") setData(undefined);
        setError(
          code === "dataset_changed"
            ? "Account or Service dataset changed. Reloaded settings."
            : "Settings changed elsewhere. Reloaded; apply your changes again.",
        );
        await load();
      } else if (cause instanceof SkillWriteError && !cause.uncertain) {
        pendingWrites.delete(cacheKey(input.dataset));
        setPending(undefined);
        setError(code);
      } else {
        setError(`${code}. Retry uses the same operation.`);
      }
    } finally {
      writing.current = false;
      if (active.current && !signal.aborted) setBusy(false);
    }
  };
  return { data, error, busy, pending, save, reload: load };
}
