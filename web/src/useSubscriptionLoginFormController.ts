import { loadedAccountControl } from "./accountControls";
import { useSubscriptionAccounts } from "./subscriptionAccounts";
import { apiFetchJson } from "./api/httpClient";
import { useEffect, useMemo, useRef, useState } from "react";
import { fetchProviderAccountLoginReadinessRaw, providerApiFetch } from "./api/providerApi";
import { productSessionSignal } from "./productSessionEnd";
import { productSyncPrincipal } from "./productSyncIdentity";
import { useStoreSelector } from "./store";
import {
  type LoginOptions,
  type LoginScope,
  type LoginView,
  loginFailure,
  loginOptions,
  subscriptionLogin,
} from "./subscriptionLoginController";

export interface LoginFormControllerProps {
  scope: LoginScope;
  request?: string;
  machine?: string;
  onStarted?: (request: string) => void;
}

function useSubscriptionLoginPolling(
  owner: ReturnType<typeof subscriptionLogin>,
  view: LoginView,
  requestMismatch: boolean,
  pollingUntil: React.RefObject<number>,
  setChecksPaused: (paused: boolean) => void,
): void {
  useEffect(() => {
    if (
      requestMismatch ||
      !view.pending ||
      view.busy ||
      loginFailure(view) !== undefined ||
      (!view.error && !["active", "binding_pending"].includes(view.observation?.status ?? ""))
    ) {
      return;
    }
    const resume = () => {
      if (document.visibilityState !== "visible") return;
      pollingUntil.current = Date.now() + 5 * 60_000;
      setChecksPaused(false);
      void owner.check();
    };
    document.addEventListener("visibilitychange", resume);
    window.addEventListener("focus", resume);
    const timer = view.error
      ? undefined
      : setTimeout(
          () => {
            if (Date.now() >= pollingUntil.current) {
              setChecksPaused(true);
              return;
            }
            if (document.visibilityState === "visible") void owner.check();
          },
          Math.min(2000, Math.max(0, pollingUntil.current - Date.now())),
        );
    return () => {
      clearTimeout(timer);
      document.removeEventListener("visibilitychange", resume);
      window.removeEventListener("focus", resume);
    };
  }, [owner, view, requestMismatch]);
}

function useUsageInvalidationRefresh(
  active: boolean,
  ownerId: string,
  setRevision: React.Dispatch<React.SetStateAction<number>>,
): void {
  useEffect(() => {
    if (!active) return;
    const onUsageChanged = (event: Event) => {
      if (
        (event as CustomEvent<string>).detail === ownerId &&
        productSyncPrincipal() === ownerId &&
        !productSessionSignal().aborted
      ) {
        setRevision((value) => value + 1);
      }
    };
    window.addEventListener("cowboy:account-usage-changed", onUsageChanged);
    return () => {
      window.removeEventListener("cowboy:account-usage-changed", onUsageChanged);
    };
  }, [active, ownerId, setRevision]);
}

function useChallengeClock(expiresAtMs: number | undefined): number {
  const [clock, setClock] = useState(Date.now);
  useEffect(() => {
    if (!expiresAtMs || expiresAtMs <= Date.now()) return;
    const timer = setTimeout(
      () => setClock(Date.now()),
      Math.min(expiresAtMs - Date.now(), 2_147_483_647),
    );
    return () => clearTimeout(timer);
  }, [expiresAtMs]);
  return clock;
}

function useLoginReadinessEffect(
  scope: LoginScope,
  machine: string,
  reference: string | undefined,
  readinessRevision: number,
  alive: React.RefObject<boolean>,
  setOptions: React.Dispatch<React.SetStateAction<LoginOptions | undefined>>,
  setMethod: React.Dispatch<React.SetStateAction<string>>,
  setError: React.Dispatch<React.SetStateAction<string>>,
  setRenewing: React.Dispatch<React.SetStateAction<boolean>>,
): void {
  const lastReadinessTarget = useRef("");
  useEffect(() => {
    const targetKey = JSON.stringify([
      machine,
      reference,
      scope.account,
      scope.owner,
      scope.provider,
    ]);
    const targetChanged = lastReadinessTarget.current !== targetKey;
    lastReadinessTarget.current = targetKey;
    if (targetChanged) {
      setOptions(undefined);
      setMethod("");
      setError("");
      setRenewing(false);
    }
    if (!machine || reference) return;
    const abort = new AbortController();
    void (async () => {
      try {
        const response = await fetchProviderAccountLoginReadinessRaw(
          scope.account,
          machine,
          AbortSignal.any([abort.signal, productSessionSignal(), AbortSignal.timeout(30_000)]),
        );
        if (!response.ok) throw new Error("Could not load login readiness.");
        const next = loginOptions(await apiFetchJson(response), scope, machine);
        if (abort.signal.aborted || !alive.current || productSyncPrincipal() !== scope.owner)
          return;
        setOptions(next);
        setMethod((prev) =>
          !targetChanged && next.methods.some((entry) => entry.available && entry.id === prev)
            ? prev
            : (next.methods.find((entry) => entry.available)?.id ?? ""),
        );
      } catch {
        if (!abort.signal.aborted && alive.current) {
          setError("Could not load login readiness. Check again to retry on this Machine.");
        }
      }
    })();
    return () => abort.abort();
  }, [
    machine,
    reference,
    readinessRevision,
    scope.account,
    scope.owner,
    scope.provider,
    alive,
    setOptions,
    setMethod,
    setError,
    setRenewing,
  ]);
}

export function useSubscriptionLoginFormController({
  scope,
  request,
  machine: initialMachine,
  onStarted,
}: LoginFormControllerProps) {
  const machines = useStoreSelector((state) => state.machines);
  const [view, setView] = useState<LoginView>({ events: [], busy: false, error: "" });
  const [machine, setMachine] = useState(initialMachine ?? "");
  const [options, setOptions] = useState<LoginOptions>();
  const [method, setMethod] = useState("");
  const [renewing, setRenewing] = useState(false);
  const [error, setError] = useState("");
  const [newSignIn, setNewSignIn] = useState(false);
  const [readinessRevision, setReadinessRevision] = useState(0);
  const [continueSavedMachine, setContinueSavedMachine] = useState(false);
  const reference = newSignIn ? undefined : request;
  const knownRequest = view.pending?.request ?? view.observation?.request_id;
  const requestMismatch = Boolean(
    reference &&
      view.pending &&
      (view.referenceMismatch || (knownRequest && knownRequest !== reference)),
  );
  const pendingMachineConflict = Boolean(
    initialMachine &&
      !reference &&
      !continueSavedMachine &&
      view.pending &&
      view.pending.machine !== initialMachine,
  );
  const alive = useRef(false);
  const pollingUntil = useRef(Date.now() + 5 * 60_000);
  const [checksPaused, setChecksPaused] = useState(false);
  const owner = useMemo(
    () =>
      subscriptionLogin(scope, {
        fetch: (path, init) =>
          providerApiFetch(path, {
            ...init,
            signal: AbortSignal.any([productSessionSignal(), AbortSignal.timeout(30_000)]),
          }),
        storage: {
          getItem: (key) => sessionStorage.getItem(key),
          setItem: (key, value) => sessionStorage.setItem(key, value),
          removeItem: (key) => sessionStorage.removeItem(key),
        },
        current: () =>
          alive.current &&
          !productSessionSignal().aborted &&
          productSyncPrincipal() === scope.owner,
        changed: setView,
        operation: () => crypto.randomUUID(),
      }),
    [scope.owner, scope.dataset, scope.account, scope.provider],
  );
  useEffect(() => {
    alive.current = true;
    owner.restore();
    if (request) void owner.resume(request);
    else if (owner.snapshot.pending) void owner.check();
    if (
      owner.snapshot.pending &&
      (!initialMachine || owner.snapshot.pending.machine === initialMachine)
    ) {
      setMachine(owner.snapshot.pending.machine);
    }
    return () => {
      alive.current = false;
    };
  }, [owner, request, initialMachine]);
  useUsageInvalidationRefresh(
    Boolean(machine && !reference && !view.pending),
    scope.owner,
    setReadinessRevision,
  );
  useLoginReadinessEffect(
    scope,
    machine,
    reference,
    readinessRevision,
    alive,
    setOptions,
    setMethod,
    setError,
    setRenewing,
  );
  useEffect(() => {
    if (newSignIn && view.observation?.request_id) onStarted?.(view.observation.request_id);
  }, [newSignIn, view.observation?.request_id, onStarted]);
  const resetChecks = () => {
    pollingUntil.current = Date.now() + 5 * 60_000;
    setChecksPaused(false);
  };
  const checkStatus = () => {
    resetChecks();
    void owner.check();
  };
  useSubscriptionLoginPolling(owner, view, requestMismatch, pollingUntil, setChecksPaused);
  const challenge = view.events.findLast((event) => event.event === "login_challenge");
  const clock = useChallengeClock(challenge?.expires_at_ms);

  // A resumed request can open without passing through the Machine picker.
  const { data } = useSubscriptionAccounts();
  const sharedCodex = scope.provider === "codex" && (options?.shared_sign_in === true ||
    (data?.dataset.dataset_id === scope.dataset && data.dataset.user_id === scope.owner &&
      loadedAccountControl(data, scope.account)?.shared_sign_in === true));
  return {
    sharedCodex,
    zh: sharedCodex && /^zh(?:-|$)/i.test(navigator.language),
    machines,
    view,
    machine,
    setMachine,
    options,
    setOptions,
    method,
    setMethod,
    renewing,
    setRenewing,
    error,
    setNewSignIn,
    setReadinessRevision,
    reference,
    knownRequest,
    requestMismatch,
    pendingMachineConflict,
    setContinueSavedMachine,
    checksPaused,
    owner,
    resetChecks,
    checkStatus,
    challenge,
    clock,
  };
}
