import { apiFetch } from "./api/httpClient";
import { productSessionSignal } from "./productSessionEnd";

export function updateIdentity(request: {
  dataset: string;
  change: {
    operation_id: string;
    member: string;
    primary: string;
    member_revision: number;
    primary_revision: number;
    registry_revision: number;
    unlink: boolean;
    confirmed: true;
  };
}) {
  return apiFetch("/api/provider-accounts/identity", {
    method: "PUT",
    headers: { "Content-Type": "application/json", "x-cowboy-dataset": request.dataset },
    expectedStatuses: [409],
    signal: productSessionSignal(),
    body: JSON.stringify(request),
  });
}
