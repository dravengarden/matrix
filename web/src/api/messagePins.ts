import type { CreatePinnedDoc, SessionPinnedDoc, PinnedDocDetail } from "./pinnedDocsApi";
import { heldReason } from "../service/serviceFunctions";

interface Meta {
  session: string;
  id: string;
  first: number;
  last: number;
  digest: string;
  created: number;
  title: string;
}
interface Snapshot {
  doc: Meta;
  text: string;
}
interface Pins {
  list(session: string, signal?: AbortSignal): Promise<Meta[]>;
  save(session: string, first: number, last: number, signal?: AbortSignal): Promise<Snapshot>;
  get(id: string, remove: boolean, signal?: AbortSignal): Promise<Snapshot>;
}
function api() {
  const value = (globalThis as { matrixPins?: Pins }).matrixPins;
  if (!value) throw new Error("Message pins unavailable");
  return value;
}
function metadata(m: Meta): SessionPinnedDoc {
  return {
    id: m.id,
    owner_user_id: "",
    session_id: m.session,
    presented_by: "human",
    status: "active",
    source_kind: "session_message",
    title: m.title,
    title_source: "controller",
    summary: null,
    change_id: null,
    workspace_path: null,
    message_id: `reply-${m.first}-${m.last}`,
    draft_id: null,
    machine_id: null,
    branch: null,
    worktree_head_sha: null,
    closed_commit_sha: null,
    revision_label: "Reply",
    spec_digest: null,
    snapshot_sha: m.digest,
    previous_snapshot_sha: null,
    promoted_to_sidebar: false,
    sidebar_folder_id: "",
    trashed_at_ms: null,
    card_id: null,
    card_event_seq: null,
    created_at_ms: m.created,
    updated_at_ms: m.created,
  };
}
function detail(s: Snapshot): PinnedDocDetail {
  return {
    doc: metadata(s.doc),
    state: "live",
    text: s.text,
    previous_text: null,
    snapshot_truncated: false,
    disk_changed: false,
    provenance: { machine_id: null, branch: null, head_sha: null },
    spec: null,
    closed_in: null,
    living_spec_targets: [],
    originating_session_status: null,
    diagnostic: null,
  };
}
export async function sessionPins(session: string, signal?: AbortSignal) {
  const docs = heldReason("message.pin", session)
    ? []
    : (await api().list(session, signal)).map(metadata);
  return { docs, active_spec_id: null };
}
export async function pinReply(session: string, body: CreatePinnedDoc, signal?: AbortSignal) {
  const match =
    "source_kind" in body &&
    body.source_kind === "session_message" &&
    /^reply-(\d+)-(\d+)$/.exec(body.message_id ?? "");
  if (!match || heldReason("message.pin", session))
    throw new Error("Only a completed reply can be pinned here.");
  return detail(await api().save(session, Number(match[1]), Number(match[2]), signal));
}
export async function readPin(id: string, signal?: AbortSignal) {
  return detail(await api().get(id, false, signal));
}
export async function unpin(id: string, signal?: AbortSignal): Promise<SessionPinnedDoc> {
  return { ...metadata((await api().get(id, true, signal)).doc), status: "unpinned" };
}
