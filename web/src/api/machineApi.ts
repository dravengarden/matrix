import { apiFetch, apiFetchStatus, apiFetchText, apiParseJson } from "./httpClient";

export function fetchServiceMetricsRaw(signal?: AbortSignal): Promise<Response> {
  return apiFetch("/api/metrics", (signal === undefined ? {} : { signal }));
}

export function refreshMachineInventoryRaw(machineId: string): Promise<Response> {
  return apiFetchStatus(`/api/machines/${encodeURIComponent(machineId)}/refresh`, { method: "POST" });
}

export function revokeMachineRaw(machineId: string): Promise<Response> {
  return apiFetchStatus(`/api/machines/${encodeURIComponent(machineId)}/revoke`, {
    method: "POST",
    credentials: "same-origin",
  });
}

export function issueMachineEnrollmentRaw(init: RequestInit): Promise<Response> {
  return apiFetch("/api/machines/enrollment", {
    method: "POST",
    cache: "no-store",
    credentials: "same-origin",
    ...init,
  });
}

export interface MachineEnrollmentPayload {
  token: string;
  machine_id: string;
  display_name: string;
  expires_in_seconds: number;
}

export async function readMachineEnrollmentResponse(
  response: Response,
): Promise<MachineEnrollmentPayload | null> {
  const text = await apiFetchText(response, true);
  if (!response.ok) throw new Error(text || response.statusText);
  try {
    return apiParseJson<MachineEnrollmentPayload | null>(response, text);
  } catch (cause) {
    // Preserve the existing actionable empty-response message after the
    // typed parser has recorded the missing JSON body as a failure.
    if (!text) throw new Error("Enrollment token missing", { cause });
    throw cause;
  }
}

export function revokeMachineEnrollmentRaw(init: RequestInit): Promise<Response> {
  return apiFetchStatus("/api/machines/enrollment", {
    method: "DELETE",
    cache: "no-store",
    credentials: "same-origin",
    ...init,
  });
}
