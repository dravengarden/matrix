import { apiFetch, apiFetchStatus } from "./httpClient";

export function fetchSessionInfoRaw(sessionId: string, signal?: AbortSignal): Promise<Response> {
  return apiFetch(`/api/sessions/${encodeURIComponent(sessionId)}/info`, (signal === undefined ? {} : { signal }));
}

export function fetchContextRolloverRaw(url: string, signal?: AbortSignal): Promise<Response> {
  return apiFetch(url, (signal === undefined ? {} : { signal }));
}

export function saveContextRolloverRaw(url: string, enabled: boolean | null): Promise<Response> {
  return apiFetch(url, {
    method: "PUT",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ enabled }),
  });
}

export function fetchCacheProtectionRaw(
  sessionId: string,
  signal?: AbortSignal,
): Promise<Response> {
  return apiFetch(`/api/sessions/${encodeURIComponent(sessionId)}/cache-protection`, {
    cache: "no-store",
    ...(signal === undefined ? {} : { signal }),
  });
}

export function triggerCacheProtectionRaw(sessionId: string): Promise<Response> {
  return apiFetchStatus(`/api/sessions/${encodeURIComponent(sessionId)}/cache-protection`, {
    method: "POST",
  });
}

export function fetchProtectedImageRaw(source: string, signal?: AbortSignal): Promise<Response> {
  return apiFetch(source, {
    credentials: "same-origin",
    ...(signal === undefined ? {} : { signal }),
  });
}

export function fetchSessionMaintenanceRaw(signal?: AbortSignal): Promise<Response> {
  return apiFetch("/api/session-maintenance", (signal === undefined ? {} : { signal }));
}

export function updateMachineMaintenanceRaw(
  machineId: string,
  payload: Record<string, boolean | null>,
): Promise<Response> {
  return apiFetch(`/api/machines/${encodeURIComponent(machineId)}/maintenance`, {
    method: "PUT",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(payload),
  });
}

export function fetchTrashPreferencesRaw(signal?: AbortSignal): Promise<Response> {
  return apiFetch("/api/preferences/trash", {
    cache: "no-store",
    ...(signal === undefined ? {} : { signal }),
  });
}

export function savePreferencesRaw(
  datasetId: string,
  body: string,
  signal?: AbortSignal,
): Promise<Response> {
  return apiFetch("/api/preferences", {
    expectedStatuses: [409, 428],
    method: "PUT",
    ...(signal === undefined ? {} : { signal }),
    headers: { "Content-Type": "application/json", "x-cowboy-dataset": datasetId },
    body,
  });
}

export function fetchSuperagentActivityRaw(
  before: string | null,
  signal?: AbortSignal,
): Promise<Response> {
  const url = `/api/superagent/activity${before ? `?before=${encodeURIComponent(before)}` : ""}`;
  return apiFetch(url, {
    cache: "no-store",
    ...(signal === undefined ? {} : { signal }),
  });
}

export function fetchLineageExploreQuestionsRaw(
  sessionId: string,
  hopId: string,
  pageId: string | number,
  suffix: string,
): Promise<Response> {
  return apiFetch(
    `/api/sessions/${encodeURIComponent(sessionId)}/lineage/${encodeURIComponent(hopId)}/question-pages/${String(pageId)}${suffix}`,
    { credentials: "same-origin" },
  );
}

export function fetchLineageHopQuestionsRaw(url: string, signal?: AbortSignal): Promise<Response> {
  return apiFetch(url, { credentials: "same-origin", signal: signal ?? null });
}
