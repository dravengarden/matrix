import { apiFetch } from "../api/httpClient";

/** A saved profile whose account has left the configuration. */
export interface LeftBrowser {
  machine_id: string;
  account_id: string;
  /** The name that the account had. */
  scope: string;
}

export function validLeftBrowsers(value: unknown): value is LeftBrowser[] {
  const text = (part: unknown) => typeof part === "string" && part.length > 0;
  return (
    Array.isArray(value) &&
    value.every(
      (row: Partial<LeftBrowser> | null) =>
        typeof row === "object" &&
        row !== null &&
        text(row.machine_id) &&
        text(row.account_id) &&
        text(row.scope),
    )
  );
}

export async function deleteLeftBrowser(
  { machine_id, account_id }: LeftBrowser,
  dataset: string,
  fetchImpl: typeof apiFetch = apiFetch,
): Promise<void> {
  const response = await fetchImpl("/api/provider-accounts/left-browsers/reset", {
    method: "POST",
    cache: "no-store",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ dataset, machine_id, account_id }),
    signal: AbortSignal.timeout(75_000),
  });
  if (!response.ok) throw new Error("The browser profile was not deleted.");
}
