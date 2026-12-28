import { apiFetch, apiFetchText, apiAcceptStatus } from "./api/httpClient";
import { joinedSession } from "./joinedSession";
import { manageSession } from "./service/manageSession";
import type { MachineSummary, SessionMeta } from "./protocol";

export type SessionHibernateFetch = (
  input: string,
  init: RequestInit,
) => Promise<Response>;

/** How the session menu offers hibernation, or `null` to hide it. */
export function hibernateAvailability(
  session: Pick<SessionMeta, "status" | "machine_id"> & { readonly id?: string },
  machines: readonly Pick<MachineSummary, "id" | "capabilities">[],
): "ready" | "busy" | null {
  const machine = machines.find((candidate) => candidate.id === session.machine_id);
  // The new Matrix names no Machines. Its service answers for the worker.
  if (!machine?.capabilities?.hibernation && !joinedSession(session.id)) return null;
  if (session.status === "running") return "ready";
  if (session.status === "busy" || session.status === "starting") return "busy";
  return null;
}

/** A worker of the new Matrix starts with the next prompt, not with a look. */
export const resumesWith = (id: string): string =>
  joinedSession(id) ? "resumes with your next message" : "resumes when you open it";

/** Free an idle session's Agent process and Machine slot; it resumes on use. */
export async function hibernateSession(
  sessionId: string,
  fetcher: SessionHibernateFetch = apiFetch,
): Promise<void> {
  if (joinedSession(sessionId)) return manageSession(sessionId, { kind: "hibernate" });
  const response = await fetcher(
    `/api/sessions/${encodeURIComponent(sessionId)}/hibernate`,
    { method: "POST" },
  );
  if (response.ok) { apiAcceptStatus(response); return; }
  const detail = (await apiFetchText(response)).trim();
  throw new Error(
    detail || `Session hibernation failed (HTTP ${String(response.status)})`,
  );
}
