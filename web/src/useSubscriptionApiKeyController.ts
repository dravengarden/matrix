import { apiFetchJson } from "./api/httpClient";
import { useState } from "react";
import { saveProviderAccountCredentialsRaw } from "./api/providerApi";
import { productSessionSignal } from "./productSessionEnd";
import type { PortableCredential } from "./subscriptionAccounts";

/** The owner-facing state of a portable account's Service-held API key. */
export function apiKeyStatus(credential: PortableCredential | undefined): {
  label: string;
  tone: "success" | "warning";
  detail?: string;
} {
  if (!credential) {
    return { label: "No API key", tone: "warning", detail: "Enter one to use this account" };
  }
  if (credential.authentication_state !== "ready") {
    return { label: "API key needs attention", tone: "warning", detail: "Enter a new key" };
  }
  return {
    label: "API key saved",
    tone: "success",
    detail:
      credential.distribution_state === "current"
        ? "Delivered to Machines"
        : "Delivery to Machines pending",
  };
}

const ERRORS: Record<string, string> = {
  invalid_secret: "Enter a single API key without line breaks.",
  account_unavailable: "This account is disabled or being removed.",
  authentication_method_unavailable:
    "This Provider no longer accepts this key type. Refresh and try again.",
  portable_account_provider_unavailable: "This Provider no longer accepts account API keys.",
  key_unconfirmed:
    "The answer was lost. Reload and check the key state before you enter it again.",
  credential_rejected: "The key does not match this Provider's credential contract.",
};

/** Never includes the key: the response carries only a code. */
export function apiKeyErrorText(code: string | undefined): string {
  return (code && ERRORS[code]) || "The key was not saved. Try again.";
}

export function useSubscriptionApiKeyController({
  account,
  method,
  credential,
  onChange,
}: {
  account: string;
  method: { id: string; label: string } | undefined;
  credential: PortableCredential | undefined;
  onChange: () => void;
}) {
  const [secret, setSecret] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const status = apiKeyStatus(credential);

  async function save(): Promise<void> {
    if (!method || !secret.trim()) return;
    setBusy(true);
    setError("");
    try {
      const response = await saveProviderAccountCredentialsRaw(
        account,
        JSON.stringify({ method: method.id, secret }),
        productSessionSignal(),
      );
      if (response.ok) {
        setSecret("");
        onChange();
        return;
      }
      const body = (await apiFetchJson(response).catch(() => undefined)) as
        | { error?: { code?: string } }
        | undefined;
      setError(apiKeyErrorText(body?.error?.code));
    } catch {
      setError(apiKeyErrorText(undefined));
    } finally {
      setBusy(false);
    }
  }

  return { secret, setSecret, busy, error, status, save };
}
