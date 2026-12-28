import {
  decodeDocumentList, decodeDocumentRead, fromService, Refusal, type T_PinMeta,
} from "../crates/service/contract.generated.ts";
import type { Call } from "./service.ts";

function metadata(m: T_PinMeta) {
  return {
    id: m.id, session_id: m.session, owner_user_id: "", presented_by: "human",
    status: "active", source_kind: "session_message", title: m.title,
    title_source: "controller", summary: null, change_id: null, workspace_path: null,
    message_id: `reply-${m.first}-${m.last}`, draft_id: null, machine_id: null,
    branch: null, worktree_head_sha: null, closed_commit_sha: null,
    revision_label: "Reply", spec_digest: null, snapshot_sha: m.digest,
    previous_snapshot_sha: null, promoted_to_sidebar: false, sidebar_folder_id: "",
    trashed_at_ms: null, card_id: null, card_event_seq: null,
    created_at_ms: m.created, updated_at_ms: m.created,
  };
}

export async function documents(call: Call, request: Request): Promise<Response> {
  const trashed = new URL(request.url).searchParams.get("include_trashed") === "true";
  const docs: ReturnType<typeof metadata>[] = [];
  let before: number | undefined;
  for (let page = 0; page < 64; page++) {
    const query = decodeDocumentRead({ trashed, ...(before === undefined ? {} : { before }) });
    if (query instanceof Refusal) break;
    const res = await call("/v1/documents", {
      method: "POST", headers: { "content-type": "application/json" },
      body: JSON.stringify(query), signal: request.signal,
    });
    if (!res.ok) return res;
    const raw: unknown = await res.json();
    const list = fromService(() => decodeDocumentList(raw));
    if (list instanceof Refusal) break;
    docs.push(...list.docs.map(metadata));
    if (list.before === undefined) return Response.json({ docs });
    if (before !== undefined && list.before >= before) break;
    before = list.before;
  }
  return Response.json({ error: "Could not read the complete document list." }, { status: 409 });
}
