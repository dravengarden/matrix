import {
  type T_PinDetail,
  type T_PinMeta,
  decodeWorkRead,
  decodePinRead,
  decodePinMessage,
  decodePinDetail,
  decodePinList,
  Refusal,
  fromService,
} from "../crates/service/contract.generated.ts";
import type { Call } from "./service.ts";
import type { Json } from "./wire.ts";

type PageDocument = Json & { id: string; message_id: string; snapshot_sha: string };
type PageDetail = Json & { doc: PageDocument; text: string };

interface Pins {
  list(session: string, signal?: AbortSignal): Promise<readonly T_PinMeta[]>;
  save(session: string, first: number, last: number, signal?: AbortSignal): Promise<T_PinDetail>;
  get(id: string, remove: boolean, signal?: AbortSignal): Promise<T_PinDetail>;
  documents(session: string, signal?: AbortSignal): Promise<PageDocument[]>;
  pin(session: string, first: number, last: number, signal?: AbortSignal): Promise<PageDetail>;
  document(id: string, remove: boolean, signal?: AbortSignal): Promise<PageDetail>;
}

export function pins(call: Call): Pins {
  async function post(
    path: string,
    body: unknown,
    signal?: AbortSignal,
  ): Promise<unknown> {
    if (body instanceof Refusal) throw new Error("Invalid message position");
    const res = await call("/v1/pins" + path, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(body),
      signal: signal ?? AbortSignal.timeout(15000),
    });
    if (!res.ok)
      throw new Error(
        "Pin unavailable. Use a completed reply of up to 262144 characters. Each session holds 128 pins.",
      );
    return res.json();
  }
  async function detail(path: string, body: unknown, signal?: AbortSignal) {
    const raw = await post(path, body, signal);
    const result = fromService(() => decodePinDetail(raw));
    if (result instanceof Refusal) throw new Error("Invalid pinned reply");
    return result;
  }
  const service = {
    async list(
      session: string,
      signal?: AbortSignal,
    ): Promise<readonly T_PinMeta[]> {
      const raw = await post("/list", decodeWorkRead({ session }), signal);
      const result = fromService(() => decodePinList(raw));
      if (
        result instanceof Refusal ||
        result.docs.some((d) => d.session !== session)
      )
        throw new Error("Invalid session pins");
      return result.docs;
    },
    async save(
      session: string,
      first: number,
      last: number,
      signal?: AbortSignal,
    ): Promise<T_PinDetail> {
      const result = await detail(
        "",
        decodePinMessage({ session, first, last }),
        signal,
      );
      if (
        result.doc.session !== session ||
        result.doc.first !== first ||
        result.doc.last !== last
      )
        throw new Error("Unexpected pinned reply");
      return result;
    },
    async get(
      id: string,
      remove: boolean,
      signal?: AbortSignal,
    ): Promise<T_PinDetail> {
      const result = await detail(
        remove ? "/remove" : "/read",
        decodePinRead({ id }),
        signal,
      );
      if (result.doc.id !== id) throw new Error("Unexpected pinned reply");
      return result;
    },
  };
  return {
    ...service,
    async documents(session: string, signal?: AbortSignal) {
      return (await service.list(session, signal)).map(metadata);
    },
    async pin(session: string, first: number, last: number, signal?: AbortSignal) {
      return pageDetail(await service.save(session, first, last, signal));
    },
    async document(id: string, remove: boolean, signal?: AbortSignal) {
      return pageDetail(await service.get(id, remove, signal));
    },
  };
}

function metadata(m: T_PinMeta) {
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
function pageDetail(s: T_PinDetail) {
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
