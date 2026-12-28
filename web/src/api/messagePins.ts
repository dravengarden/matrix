import type { CreatePinnedDoc, SessionPinnedDoc, PinnedDocDetail } from "./pinnedDocsApi";
import { heldReason } from "../service/serviceFunctions";

interface Pins {
  documents(session: string, signal?: AbortSignal): Promise<SessionPinnedDoc[]>;
  pin(session: string, first: number, last: number, signal?: AbortSignal): Promise<PinnedDocDetail>;
  document(id: string, remove: boolean, signal?: AbortSignal): Promise<PinnedDocDetail>;
}
function api() {
  const value = (globalThis as { matrixPins?: Pins }).matrixPins;
  if (!value) throw new Error("Message pins unavailable");
  return value;
}
export async function sessionPins(session: string, signal?: AbortSignal) {
  const docs = heldReason("message.pin", session)
    ? []
    : await api().documents(session, signal);
  return { docs, active_spec_id: null };
}
export async function pinReply(session: string, body: CreatePinnedDoc, signal?: AbortSignal) {
  const match =
    "source_kind" in body &&
    body.source_kind === "session_message" &&
    /^reply-(\d+)-(\d+)$/.exec(body.message_id ?? "");
  if (!match || heldReason("message.pin", session))
    throw new Error("Only a completed reply can be pinned here.");
  return api().pin(session, Number(match[1]), Number(match[2]), signal);
}
export async function readPin(id: string, signal?: AbortSignal) {
  return api().document(id, false, signal);
}
export async function unpin(id: string, signal?: AbortSignal): Promise<SessionPinnedDoc> {
  return { ...(await api().document(id, true, signal)).doc, status: "unpinned" };
}
