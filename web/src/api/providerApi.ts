import { apiFetch, apiFetchStatus } from "./httpClient";

export function providerApiFetch(input: RequestInfo | URL, init?: RequestInit): Promise<Response> {
  return apiFetch(input, init);
}

export function installMachinePluginRaw(
  machineId: string,
  providerId: string,
  init: RequestInit,
): Promise<Response> {
  return apiFetch(
    `/api/machines/${encodeURIComponent(machineId)}/plugins/${encodeURIComponent(providerId)}`,
    { method: "POST", ...init },
  );
}

export function deleteProviderAuthRaw(providerId: string): Promise<Response> {
  return apiFetchStatus(`/api/plugins/${encodeURIComponent(providerId)}/auth`, {
    method: "DELETE",
  });
}

export function fetchProviderUsageActivityRaw(
  provider: string,
  queryString: string,
  signal?: AbortSignal,
): Promise<Response> {
  return apiFetch(`/api/usage/${encodeURIComponent(provider)}/activity?${queryString}`, (signal === undefined ? {} : { signal }));
}

export function fetchDiagnosticLogsRaw(url: string, signal?: AbortSignal): Promise<Response> {
  return apiFetch(url, signal ? { signal } : {});
}

export function fetchDiagnosticLogDetailRaw(entryId: string): Promise<Response> {
  return apiFetch(`/api/logs/${encodeURIComponent(entryId)}`);
}

export function fetchProviderAccountsRaw(signal?: AbortSignal): Promise<Response> {
  return apiFetch("/api/provider-accounts", {
    cache: "no-store",
    ...(signal === undefined ? {} : { signal }),
  });
}

export function putProviderAccountsRaw(body: string, signal?: AbortSignal): Promise<Response> {
  return apiFetch("/api/provider-accounts", {
    method: "PUT",
    headers: { "Content-Type": "application/json" },
    ...(signal === undefined ? {} : { signal }),
    body,
  });
}

export function saveProviderAccountCredentialsRaw(
  account: string,
  body: string,
  signal?: AbortSignal,
): Promise<Response> {
  return apiFetchStatus(`/api/provider-accounts/${encodeURIComponent(account)}/credentials`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    cache: "no-store",
    ...(signal === undefined ? {} : { signal }),
    body,
  });
}

export function fetchProviderAccountLoginReadinessRaw(
  account: string,
  machineId: string,
  signal?: AbortSignal,
): Promise<Response> {
  return apiFetch(
    `/api/provider-accounts/${account}/login?machine_id=${encodeURIComponent(machineId)}`,
    {
      cache: "no-store",
      ...(signal === undefined ? {} : { signal }),
    },
  );
}

export function fetchProviderAccountLoginsPageRaw(
  account: string,
  afterMachine: string,
  signal?: AbortSignal,
): Promise<Response> {
  return apiFetch(
    `/api/provider-accounts/${account}/logins?limit=20&after_machine=${encodeURIComponent(afterMachine)}`,
    {
      cache: "no-store",
      ...(signal === undefined ? {} : { signal }),
    },
  );
}

export function fetchProviderAccountRevocationRaw(
  path: string,
  signal?: AbortSignal,
): Promise<Response> {
  return apiFetch(path, {
    cache: "no-store",
    ...(signal === undefined ? {} : { signal }),
  });
}

export function postProviderAccountRevocationRaw(
  path: string,
  body: string,
  signal?: AbortSignal,
): Promise<Response> {
  return apiFetch(path, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    ...(signal === undefined ? {} : { signal }),
    body,
  });
}
