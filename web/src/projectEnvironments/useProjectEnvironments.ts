import { useCallback, useEffect, useState } from "react";
import { type EnvironmentDocument, projectEnvironmentsApi } from "../api/projectEnvironments";
import type { EnvironmentRequest } from "./model";

const message = (cause: unknown, fallback: string): string =>
  cause instanceof Error && cause.message ? cause.message : fallback;

/** One agent request: the stored document beside it, and its approval. */
export function useEnvironmentRequest(request: EnvironmentRequest | null) {
  const [operation] = useState(() => crypto.randomUUID());
  const [current, setCurrent] = useState<EnvironmentDocument | null>();
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [done, setDone] = useState(false);
  useEffect(() => {
    if (!request) return;
    let live = true;
    projectEnvironmentsApi.get(request.slug).then(
      (document) => live && setCurrent(document),
      (cause: unknown) => live && setError(message(cause, "Could not load the current settings")),
    );
    return () => {
      live = false;
    };
  }, [request]);
  const approve = async (): Promise<void> => {
    if (!request) return;
    setBusy(true);
    setError("");
    try {
      await projectEnvironmentsApi.save(request.slug, request.revision, request.fields, operation);
      setDone(true);
    } catch (cause) {
      setError(message(cause, "Could not save the change"));
    } finally {
      setBusy(false);
    }
  };
  return { current, error, busy, done, approve };
}

/** The stored environments and the removal of one. */
export function useProjectEnvironments() {
  const [documents, setDocuments] = useState<EnvironmentDocument[]>();
  const [loadError, setLoadError] = useState("");
  const [target, setTarget] = useState<{ document: EnvironmentDocument; operation: string }>();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const load = useCallback(
    (): Promise<void> =>
      projectEnvironmentsApi.list().then(
        (stored) => {
          setDocuments(stored);
          setLoadError("");
        },
        (cause: unknown) =>
          setLoadError(message(cause, "Could not load project environments")),
      ),
    [],
  );
  useEffect(() => {
    load().catch((cause: unknown) => setLoadError(message(cause, "Could not load")));
  }, [load]);
  const remove = async (): Promise<void> => {
    if (!target) return;
    setBusy(true);
    setError("");
    try {
      await projectEnvironmentsApi.remove(target.document, target.operation);
      setTarget(undefined);
      await load();
    } catch (cause) {
      setError(message(cause, "Could not remove the settings"));
    } finally {
      setBusy(false);
    }
  };
  const select = (document: EnvironmentDocument | undefined): void => {
    setError("");
    setTarget(document && { document, operation: crypto.randomUUID() });
  };
  return { documents, loadError, target: target?.document, busy, error, select, remove };
}
