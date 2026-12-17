import { useCallback, useEffect, useState } from "react";
import { type EnvironmentDocument, projectEnvironmentsApi } from "../api/projectEnvironments";
import { needsBrowserForCardeaPasskey } from "../auth/cardeaPasskey";
import { addDualEventListener } from "../nativeBridge";
import {
  MATRIX_NATIVE_AUTHENTICATION_BROWSER_CLOSED_EVENT,
  NATIVE_AUTHENTICATION_BROWSER_CLOSED_EVENT,
  openAuthenticationUrl,
} from "../openExternal";
import { type EnvironmentRequest, environmentRequestUrl, requestIsStored } from "./model";

const message = (cause: unknown, fallback: string): string =>
  cause instanceof Error && cause.message ? cause.message : fallback;

/** One agent request: the stored document beside it, and its approval. */
export function useEnvironmentRequest(request: EnvironmentRequest | null) {
  const [operation] = useState(() => crypto.randomUUID());
  const [current, setCurrent] = useState<EnvironmentDocument | null>();
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [done, setDone] = useState(false);
  const [inBrowser] = useState(needsBrowserForCardeaPasskey);
  useEffect(() => {
    if (!request) return;
    let live = true;
    const load = (): void => {
      projectEnvironmentsApi.get(request.slug).then(
        (document) => {
          if (!live) return;
          setCurrent(document);
          if (requestIsStored(request, document)) setDone(true);
        },
        (cause: unknown) =>
          live && setError(message(cause, "Could not load the current settings")),
      );
    };
    load();
    // The approval may have happened in a browser beside this app.
    if (inBrowser) globalThis.addEventListener("focus", load);
    const offClosed = addDualEventListener(
      globalThis,
      MATRIX_NATIVE_AUTHENTICATION_BROWSER_CLOSED_EVENT,
      NATIVE_AUTHENTICATION_BROWSER_CLOSED_EVENT,
      load,
    );
    return () => {
      live = false;
      globalThis.removeEventListener("focus", load);
      offClosed();
    };
  }, [request, inBrowser]);
  const approve = async (): Promise<void> => {
    if (!request) return;
    if (inBrowser) {
      const { hash, origin } = globalThis.location;
      openAuthenticationUrl(environmentRequestUrl(hash, origin));
      return;
    }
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
  return { current, error, busy, done, inBrowser, approve };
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
