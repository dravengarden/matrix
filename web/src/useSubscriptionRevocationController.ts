import { apiFetchJson } from "./api/httpClient";
import { clearDualStorage, readDualStorage } from "./storageCompat";
import { useEffect, useRef, useState } from "react";
import {
  fetchProviderAccountRevocationRaw,
  postProviderAccountRevocationRaw,
} from "./api/providerApi";
import { productSessionSignal } from "./productSessionEnd";
import { productSyncPrincipal } from "./productSyncIdentity";

export interface RevocationProgress {
  status: "not_started" | "revoking" | "completed";
  account_id: string;
  completion?: { account_completed: boolean; missing: { kind: string; target: string }[] };
}

export interface RevocationPending {
  operation: string;
  dataset: string;
  expected_revision: number;
}

export function validRevocationPending(
  value: unknown,
  dataset: string,
): value is RevocationPending {
  if (typeof value !== "object" || value === null || Array.isArray(value)) return false;
  const input = value as Record<string, unknown>;
  return (
    Object.keys(input).every((key) =>
      ["operation", "dataset", "expected_revision"].includes(key),
    ) &&
    typeof input.operation === "string" &&
    /^[A-Za-z0-9_-]{1,128}$/.test(input.operation) &&
    input.dataset === dataset &&
    Number.isSafeInteger(input.expected_revision) &&
    Number(input.expected_revision) >= 0
  );
}

export function revocationProgress(value: unknown, account: string): RevocationProgress {
  const input = value as RevocationProgress | null;
  if (
    !input ||
    input.account_id !== account ||
    !["not_started", "revoking", "completed"].includes(input.status) ||
    (input.status !== "not_started" &&
      (!input.completion ||
        typeof input.completion.account_completed !== "boolean" ||
        !Array.isArray(input.completion.missing) ||
        !input.completion.missing.every(
          (item) => item && typeof item.kind === "string" && typeof item.target === "string",
        ))) ||
    (input.status === "completed" &&
      (!input.completion?.account_completed || input.completion.missing.length !== 0))
  ) {
    throw new Error("Invalid revocation status. Completion is not confirmed.");
  }
  return input;
}

export function useSubscriptionRevocationController({
  account,
  owner,
  dataset,
  revision,
  onChange,
}: {
  account: string;
  owner: string;
  dataset: string;
  revision: number;
  onChange: () => void;
}) {
  const [open, setOpen] = useState(false);
  const [progress, setProgress] = useState<RevocationProgress>();
  const [pending, setPending] = useState<RevocationPending>();
  const [busy, setBusy] = useState(false);
  const [ready, setReady] = useState(false);
  const [error, setError] = useState("");
  const alive = useRef(false);
  const locked = useRef(false);
  const key = `matrix:subscription-revocation:${owner}:${account}`;
  const legacyKey = `cowboy:subscription-revocation:${owner}:${account}`;
  const path = `/api/provider-accounts/${account}/revocation`;
  const current = () =>
    alive.current && !productSessionSignal().aborted && productSyncPrincipal() === owner;

  useEffect(() => {
    alive.current = true;
    try {
      const saved = readDualStorage(key, legacyKey, sessionStorage);
      if (saved) {
        const input: unknown = JSON.parse(saved);
        if (!validRevocationPending(input, dataset)) throw new Error();
        setPending(input);
      }
      setReady(true);
    } catch {
      setError("Saved revocation could not be read. No new operation will start.");
    }
    return () => {
      alive.current = false;
    };
  }, [key, dataset]);

  async function read(): Promise<void> {
    const response = await fetchProviderAccountRevocationRaw(path, productSessionSignal());
    const body: unknown = await apiFetchJson(response);
    if (!response.ok) {
      if (current()) setProgress(undefined);
      const code = (body as { error?: { code?: unknown } } | null)?.error?.code;
      throw new Error(
        code === "account_not_found"
          ? "This account is no longer available. Reopen subscriptions."
          : code === "revocation_plan_ambiguous"
            ? "Cleanup has conflicting plans and requires repair."
            : "Could not read cleanup status.",
      );
    }
    const value = revocationProgress(body, account);
    if (current()) {
      setProgress(value);
      if (value.status !== "not_started") onChange();
    }
  }

  async function run(action: "read" | "start" | "resume"): Promise<void> {
    if (!ready || locked.current || !current()) return;
    locked.current = true;
    setBusy(true);
    setError("");
    try {
      if (action !== "read") {
        let input: RevocationPending | { dataset: string };
        if (action === "start") {
          input = pending ?? {
            operation: crypto.randomUUID(),
            dataset,
            expected_revision: revision,
          };
          if (!validRevocationPending(input, dataset)) throw new Error("Account dataset changed.");
          sessionStorage.setItem(key, JSON.stringify(input));
          setPending(input);
        } else {
          input = { dataset };
        }
        const response = await postProviderAccountRevocationRaw(
          path + (action === "resume" ? "/reconcile" : ""),
          JSON.stringify(input),
          productSessionSignal(),
        );
        const value = (await apiFetchJson(response)) as {
          error?: { code?: string };
          account_id?: string;
          status?: string;
        };
        if (!current()) return;
        if (!response.ok) {
          if (
            action === "start" &&
            response.status === 409 &&
            ["revision_conflict", "account_revoking", "account_not_found"].includes(
              value.error?.code ?? "",
            )
          ) {
            clearDualStorage(key, legacyKey, sessionStorage);
            setPending(undefined);
            onChange();
            await read();
            if (value.error?.code === "account_revoking") return;
            throw new Error("Subscriptions changed. Review the refreshed list and confirm again.");
          }
          await read();
          throw new Error("Cleanup is not confirmed. Check status or retry the same operation.");
        }
        if (action === "start") {
          if (
            value.account_id !== account ||
            !["revoking", "completed"].includes(value.status ?? "")
          ) {
            throw new Error("Revocation response does not match this account.");
          }
          clearDualStorage(key, legacyKey, sessionStorage);
          setPending(undefined);
        }
      }
      await read();
    } catch (cause) {
      if (current()) {
        setError(
          `Cleanup is not confirmed. ${cause instanceof Error ? cause.message : "Check status or retry the same operation."}`,
        );
      }
    } finally {
      locked.current = false;
      if (current()) setBusy(false);
    }
  }

  return { open, setOpen, progress, pending, busy, ready, error, run };
}
