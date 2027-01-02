// Generated from contract.tsp. Do not edit.
export * from "./contract.part8.generated.ts";
import { Refusal, record, refusal, newer, type T_Id, decodeId, type T_Detail, decodeDetail, type T_AnswerInput, decodeAnswerInput, type T_PromptText, decodePromptText, type T_CallFlag, decodeCallFlag, type T_Count, decodeCount, array, type T_BlockedAccounts, decodeBlockedAccounts, type T_DraftMark, decodeDraftMark, type T_Attachments, decodeAttachments, type T_DraftSchedule, decodeDraftSchedule, type T_TranscriptLimit, decodeTranscriptLimit, type T_SearchText, decodeSearchText, type T_Erase, decodeErase, type T_Erased, decodeErased, type T_KeepFor, decodeKeepFor, type T_Gone, decodeGone, type T_GoneItems, decodeGoneItems, type T_DraftsGone, decodeDraftsGone, type T_KeptItems, decodeKeptItems, type T_Retention, decodeRetention, type T_FileName, decodeFileName, type T_FilePath, decodeFilePath, type T_UploadDigest, decodeUploadDigest, type T_VisibilityIds, decodeVisibilityIds } from "./contract.part8.generated.ts";


export type T_SideRead = { readonly session: T_Id; readonly operation?: T_Id };

export function decodeSideRead(raw: unknown): T_SideRead | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "operation"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  const v_operation = Object.hasOwn(raw, "operation") ? decodeId(raw["operation"]) : undefined;
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  return { session: v_session, ...(v_operation === undefined ? {} : { operation: v_operation }) };
}

export type T_SideState = "ready" | "pending" | "answered" | "refused" | "unclear";

export function decodeSideState(raw: unknown): T_SideState | Refusal {
  return raw === "ready" || raw === "pending" || raw === "answered" || raw === "refused" || raw === "unclear" ? raw : new Refusal("", "ready | pending | answered | refused | unclear", raw);
}

export type T_SideReply = { readonly state: T_SideState; readonly worker?: T_Detail; readonly operation?: T_Id; readonly question?: T_AnswerInput; readonly answer?: T_PromptText; readonly streaming?: T_CallFlag; readonly multi_turn?: T_CallFlag; readonly cancel?: T_CallFlag; readonly status?: T_Detail; readonly partial?: T_PromptText; readonly cancelled?: T_CallFlag; readonly synthetic?: T_CallFlag };

export function decodeSideReply(raw: unknown): T_SideReply | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["state", "worker", "operation", "question", "answer", "streaming", "multi_turn", "cancel", "status", "partial", "cancelled", "synthetic"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "state")) return new Refusal("state", "required");
  const v_state = decodeSideState(raw["state"]);
  if (v_state instanceof Refusal) return v_state.at("state");
  const v_worker = Object.hasOwn(raw, "worker") ? decodeDetail(raw["worker"]) : undefined;
  if (v_worker instanceof Refusal) return v_worker.at("worker");
  const v_operation = Object.hasOwn(raw, "operation") ? decodeId(raw["operation"]) : undefined;
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  const v_question = Object.hasOwn(raw, "question") ? decodeAnswerInput(raw["question"]) : undefined;
  if (v_question instanceof Refusal) return v_question.at("question");
  const v_answer = Object.hasOwn(raw, "answer") ? decodePromptText(raw["answer"]) : undefined;
  if (v_answer instanceof Refusal) return v_answer.at("answer");
  const v_streaming = Object.hasOwn(raw, "streaming") ? decodeCallFlag(raw["streaming"]) : undefined;
  if (v_streaming instanceof Refusal) return v_streaming.at("streaming");
  const v_multi_turn = Object.hasOwn(raw, "multi_turn") ? decodeCallFlag(raw["multi_turn"]) : undefined;
  if (v_multi_turn instanceof Refusal) return v_multi_turn.at("multi_turn");
  const v_cancel = Object.hasOwn(raw, "cancel") ? decodeCallFlag(raw["cancel"]) : undefined;
  if (v_cancel instanceof Refusal) return v_cancel.at("cancel");
  const v_status = Object.hasOwn(raw, "status") ? decodeDetail(raw["status"]) : undefined;
  if (v_status instanceof Refusal) return v_status.at("status");
  const v_partial = Object.hasOwn(raw, "partial") ? decodePromptText(raw["partial"]) : undefined;
  if (v_partial instanceof Refusal) return v_partial.at("partial");
  const v_cancelled = Object.hasOwn(raw, "cancelled") ? decodeCallFlag(raw["cancelled"]) : undefined;
  if (v_cancelled instanceof Refusal) return v_cancelled.at("cancelled");
  const v_synthetic = Object.hasOwn(raw, "synthetic") ? decodeCallFlag(raw["synthetic"]) : undefined;
  if (v_synthetic instanceof Refusal) return v_synthetic.at("synthetic");
  return { state: v_state, ...(v_worker === undefined ? {} : { worker: v_worker }), ...(v_operation === undefined ? {} : { operation: v_operation }), ...(v_question === undefined ? {} : { question: v_question }), ...(v_answer === undefined ? {} : { answer: v_answer }), ...(v_streaming === undefined ? {} : { streaming: v_streaming }), ...(v_multi_turn === undefined ? {} : { multi_turn: v_multi_turn }), ...(v_cancel === undefined ? {} : { cancel: v_cancel }), ...(v_status === undefined ? {} : { status: v_status }), ...(v_partial === undefined ? {} : { partial: v_partial }), ...(v_cancelled === undefined ? {} : { cancelled: v_cancelled }), ...(v_synthetic === undefined ? {} : { synthetic: v_synthetic }) };
}

export type T_SupervisorAsk = { readonly session: T_Id; readonly enabled?: T_CallFlag };

export function decodeSupervisorAsk(raw: unknown): T_SupervisorAsk | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "enabled"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  const v_enabled = Object.hasOwn(raw, "enabled") ? decodeCallFlag(raw["enabled"]) : undefined;
  if (v_enabled instanceof Refusal) return v_enabled.at("enabled");
  return { session: v_session, ...(v_enabled === undefined ? {} : { enabled: v_enabled }) };
}

export type T_SupervisorHold = { readonly account: T_Id; readonly provider: T_Id; readonly group?: T_Id; readonly reason: T_Detail; readonly reset?: T_Count };

export function decodeSupervisorHold(raw: unknown): T_SupervisorHold | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["account", "provider", "group", "reason", "reset"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "account")) return new Refusal("account", "required");
  const v_account = decodeId(raw["account"]);
  if (v_account instanceof Refusal) return v_account.at("account");
  if (!Object.hasOwn(raw, "provider")) return new Refusal("provider", "required");
  const v_provider = decodeId(raw["provider"]);
  if (v_provider instanceof Refusal) return v_provider.at("provider");
  const v_group = Object.hasOwn(raw, "group") ? decodeId(raw["group"]) : undefined;
  if (v_group instanceof Refusal) return v_group.at("group");
  if (!Object.hasOwn(raw, "reason")) return new Refusal("reason", "required");
  const v_reason = decodeDetail(raw["reason"]);
  if (v_reason instanceof Refusal) return v_reason.at("reason");
  const v_reset = Object.hasOwn(raw, "reset") ? decodeCount(raw["reset"]) : undefined;
  if (v_reset instanceof Refusal) return v_reset.at("reset");
  return { account: v_account, provider: v_provider, ...(v_group === undefined ? {} : { group: v_group }), reason: v_reason, ...(v_reset === undefined ? {} : { reset: v_reset }) };
}

export type T_SupervisorChild = { readonly session: T_Id; readonly title: T_Detail; readonly prompt: T_Id; readonly since: T_Count; readonly hold: T_SupervisorHold };

export function decodeSupervisorChild(raw: unknown): T_SupervisorChild | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "title", "prompt", "since", "hold"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "title")) return new Refusal("title", "required");
  const v_title = decodeDetail(raw["title"]);
  if (v_title instanceof Refusal) return v_title.at("title");
  if (!Object.hasOwn(raw, "prompt")) return new Refusal("prompt", "required");
  const v_prompt = decodeId(raw["prompt"]);
  if (v_prompt instanceof Refusal) return v_prompt.at("prompt");
  if (!Object.hasOwn(raw, "since")) return new Refusal("since", "required");
  const v_since = decodeCount(raw["since"]);
  if (v_since instanceof Refusal) return v_since.at("since");
  if (!Object.hasOwn(raw, "hold")) return new Refusal("hold", "required");
  const v_hold = decodeSupervisorHold(raw["hold"]);
  if (v_hold instanceof Refusal) return v_hold.at("hold");
  return { session: v_session, title: v_title, prompt: v_prompt, since: v_since, hold: v_hold };
}

export type T_SupervisorChildren = readonly T_SupervisorChild[];

export function decodeSupervisorChildren(raw: unknown): T_SupervisorChildren | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 256) return new Refusal("", "length <= 256", raw.length);
  const values = new Array<T_SupervisorChild>();
  for (const item of raw) {
    const value = decodeSupervisorChild(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_SupervisorView = { readonly global: T_CallFlag; readonly enabled: T_CallFlag; readonly eligible: T_CallFlag; readonly hold?: T_SupervisorHold; readonly children: T_SupervisorChildren; readonly blocked: T_BlockedAccounts };

export function decodeSupervisorView(raw: unknown): T_SupervisorView | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["global", "enabled", "eligible", "hold", "children", "blocked"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "global")) return new Refusal("global", "required");
  const v_global = decodeCallFlag(raw["global"]);
  if (v_global instanceof Refusal) return v_global.at("global");
  if (!Object.hasOwn(raw, "enabled")) return new Refusal("enabled", "required");
  const v_enabled = decodeCallFlag(raw["enabled"]);
  if (v_enabled instanceof Refusal) return v_enabled.at("enabled");
  if (!Object.hasOwn(raw, "eligible")) return new Refusal("eligible", "required");
  const v_eligible = decodeCallFlag(raw["eligible"]);
  if (v_eligible instanceof Refusal) return v_eligible.at("eligible");
  const v_hold = Object.hasOwn(raw, "hold") ? decodeSupervisorHold(raw["hold"]) : undefined;
  if (v_hold instanceof Refusal) return v_hold.at("hold");
  if (!Object.hasOwn(raw, "children")) return new Refusal("children", "required");
  const v_children = decodeSupervisorChildren(raw["children"]);
  if (v_children instanceof Refusal) return v_children.at("children");
  if (!Object.hasOwn(raw, "blocked")) return new Refusal("blocked", "required");
  const v_blocked = decodeBlockedAccounts(raw["blocked"]);
  if (v_blocked instanceof Refusal) return v_blocked.at("blocked");
  return { global: v_global, enabled: v_enabled, eligible: v_eligible, ...(v_hold === undefined ? {} : { hold: v_hold }), children: v_children, blocked: v_blocked };
}

export type T_TimeDraft = { readonly operation: T_Id; readonly session: T_Id; readonly draft?: T_DraftMark; readonly text?: T_PromptText; readonly content?: T_Attachments; readonly schedule?: T_DraftSchedule };

export function decodeTimeDraft(raw: unknown): T_TimeDraft | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["operation", "session", "draft", "text", "content", "schedule"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  const v_draft = Object.hasOwn(raw, "draft") ? decodeDraftMark(raw["draft"]) : undefined;
  if (v_draft instanceof Refusal) return v_draft.at("draft");
  const v_text = Object.hasOwn(raw, "text") ? decodePromptText(raw["text"]) : undefined;
  if (v_text instanceof Refusal) return v_text.at("text");
  const v_content = Object.hasOwn(raw, "content") ? decodeAttachments(raw["content"]) : undefined;
  if (v_content instanceof Refusal) return v_content.at("content");
  const v_schedule = Object.hasOwn(raw, "schedule") ? decodeDraftSchedule(raw["schedule"]) : undefined;
  if (v_schedule instanceof Refusal) return v_schedule.at("schedule");
  return { operation: v_operation, session: v_session, ...(v_draft === undefined ? {} : { draft: v_draft }), ...(v_text === undefined ? {} : { text: v_text }), ...(v_content === undefined ? {} : { content: v_content }), ...(v_schedule === undefined ? {} : { schedule: v_schedule }) };
}

export type T_TranscriptAsk = { readonly session: T_Id; readonly before?: T_Count; readonly after?: T_Count; readonly limit?: T_TranscriptLimit };

export function decodeTranscriptAsk(raw: unknown): T_TranscriptAsk | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "before", "after", "limit"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  const v_before = Object.hasOwn(raw, "before") ? decodeCount(raw["before"]) : undefined;
  if (v_before instanceof Refusal) return v_before.at("before");
  const v_after = Object.hasOwn(raw, "after") ? decodeCount(raw["after"]) : undefined;
  if (v_after instanceof Refusal) return v_after.at("after");
  const v_limit = Object.hasOwn(raw, "limit") ? decodeTranscriptLimit(raw["limit"]) : undefined;
  if (v_limit instanceof Refusal) return v_limit.at("limit");
  return { session: v_session, ...(v_before === undefined ? {} : { before: v_before }), ...(v_after === undefined ? {} : { after: v_after }), ...(v_limit === undefined ? {} : { limit: v_limit }) };
}

export type T_TranscriptSearch = { readonly session: T_Id; readonly text: T_SearchText; readonly before?: T_Count };

export function decodeTranscriptSearch(raw: unknown): T_TranscriptSearch | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "text", "before"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "text")) return new Refusal("text", "required");
  const v_text = decodeSearchText(raw["text"]);
  if (v_text instanceof Refusal) return v_text.at("text");
  const v_before = Object.hasOwn(raw, "before") ? decodeCount(raw["before"]) : undefined;
  if (v_before instanceof Refusal) return v_before.at("before");
  return { session: v_session, text: v_text, ...(v_before === undefined ? {} : { before: v_before }) };
}

export type T_TrashAsk = T_Erase | T_Erased | T_KeepFor | T_Gone;

export function decodeTrashAsk(raw: unknown): T_TrashAsk | Refusal {
  if (!record(raw) || !Object.hasOwn(raw, "tag")) return refusal;
  switch (raw["tag"]) {
    case "erase": return decodeErase(raw);
    case "erased": return decodeErased(raw);
    case "keep_for": return decodeKeepFor(raw);
    case "gone": return decodeGone(raw);
    default: return new Refusal("tag", "known variant", raw["tag"]);
  }
}

export type T_TrashState = { readonly done?: T_CallFlag; readonly gone: T_GoneItems; readonly drafts?: T_DraftsGone; readonly kept: T_KeptItems; readonly retention?: T_Retention };

export function decodeTrashState(raw: unknown): T_TrashState | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["done", "gone", "drafts", "kept", "retention"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  const v_done = Object.hasOwn(raw, "done") ? decodeCallFlag(raw["done"]) : undefined;
  if (v_done instanceof Refusal) return v_done.at("done");
  if (!Object.hasOwn(raw, "gone")) return new Refusal("gone", "required");
  const v_gone = decodeGoneItems(raw["gone"]);
  if (v_gone instanceof Refusal) return v_gone.at("gone");
  const v_drafts = Object.hasOwn(raw, "drafts") ? decodeDraftsGone(raw["drafts"]) : undefined;
  if (v_drafts instanceof Refusal) return v_drafts.at("drafts");
  if (!Object.hasOwn(raw, "kept")) return new Refusal("kept", "required");
  const v_kept = decodeKeptItems(raw["kept"]);
  if (v_kept instanceof Refusal) return v_kept.at("kept");
  const v_retention = Object.hasOwn(raw, "retention") ? decodeRetention(raw["retention"]) : undefined;
  if (v_retention instanceof Refusal) return v_retention.at("retention");
  return { ...(v_done === undefined ? {} : { done: v_done }), gone: v_gone, ...(v_drafts === undefined ? {} : { drafts: v_drafts }), kept: v_kept, ...(v_retention === undefined ? {} : { retention: v_retention }) };
}

export type T_TreeEntry = { readonly name: T_FileName; readonly directory: T_CallFlag };

export function decodeTreeEntry(raw: unknown): T_TreeEntry | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["name", "directory"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "name")) return new Refusal("name", "required");
  const v_name = decodeFileName(raw["name"]);
  if (v_name instanceof Refusal) return v_name.at("name");
  if (!Object.hasOwn(raw, "directory")) return new Refusal("directory", "required");
  const v_directory = decodeCallFlag(raw["directory"]);
  if (v_directory instanceof Refusal) return v_directory.at("directory");
  return { name: v_name, directory: v_directory };
}

export type T_TreeEntries = readonly T_TreeEntry[];

export function decodeTreeEntries(raw: unknown): T_TreeEntries | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 500) return new Refusal("", "length <= 500", raw.length);
  const values = new Array<T_TreeEntry>();
  for (const item of raw) {
    const value = decodeTreeEntry(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_Tree = { readonly entries: T_TreeEntries; readonly truncated: T_CallFlag };

export function decodeTree(raw: unknown): T_Tree | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["entries", "truncated"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "entries")) return new Refusal("entries", "required");
  const v_entries = decodeTreeEntries(raw["entries"]);
  if (v_entries instanceof Refusal) return v_entries.at("entries");
  if (!Object.hasOwn(raw, "truncated")) return new Refusal("truncated", "required");
  const v_truncated = decodeCallFlag(raw["truncated"]);
  if (v_truncated instanceof Refusal) return v_truncated.at("truncated");
  return { entries: v_entries, truncated: v_truncated };
}

export type T_TreeAsk = { readonly session: T_Id; readonly path: T_FilePath };

export function decodeTreeAsk(raw: unknown): T_TreeAsk | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "path"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "path")) return new Refusal("path", "required");
  const v_path = decodeFilePath(raw["path"]);
  if (v_path instanceof Refusal) return v_path.at("path");
  return { session: v_session, path: v_path };
}

export type T_UploadReceipt = { readonly digest: T_UploadDigest; readonly bytes: T_Count; readonly media: T_Detail };

export function decodeUploadReceipt(raw: unknown): T_UploadReceipt | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["digest", "bytes", "media"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "digest")) return new Refusal("digest", "required");
  const v_digest = decodeUploadDigest(raw["digest"]);
  if (v_digest instanceof Refusal) return v_digest.at("digest");
  if (!Object.hasOwn(raw, "bytes")) return new Refusal("bytes", "required");
  const v_bytes = decodeCount(raw["bytes"]);
  if (v_bytes instanceof Refusal) return v_bytes.at("bytes");
  if (!Object.hasOwn(raw, "media")) return new Refusal("media", "required");
  const v_media = decodeDetail(raw["media"]);
  if (v_media instanceof Refusal) return v_media.at("media");
  return { digest: v_digest, bytes: v_bytes, media: v_media };
}

export type T_VisibilityRead = { readonly session: T_Id; readonly call_ids: T_VisibilityIds };

export function decodeVisibilityRead(raw: unknown): T_VisibilityRead | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "call_ids"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "call_ids")) return new Refusal("call_ids", "required");
  const v_call_ids = decodeVisibilityIds(raw["call_ids"]);
  if (v_call_ids instanceof Refusal) return v_call_ids.at("call_ids");
  return { session: v_session, call_ids: v_call_ids };
}

export type T_VisibilityResult = { readonly call_ids: T_VisibilityIds };

export function decodeVisibilityResult(raw: unknown): T_VisibilityResult | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["call_ids"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "call_ids")) return new Refusal("call_ids", "required");
  const v_call_ids = decodeVisibilityIds(raw["call_ids"]);
  if (v_call_ids instanceof Refusal) return v_call_ids.at("call_ids");
  return { call_ids: v_call_ids };
}

export type T_WorkKind = "tool" | "terminal" | "subagent";

export function decodeWorkKind(raw: unknown): T_WorkKind | Refusal {
  return raw === "tool" || raw === "terminal" || raw === "subagent" ? raw : new Refusal("", "tool | terminal | subagent", raw);
}

export type T_WorkStatus = "queued" | "starting" | "running" | "waiting_input" | "stopping";

export function decodeWorkStatus(raw: unknown): T_WorkStatus | Refusal {
  return raw === "queued" || raw === "starting" || raw === "running" || raw === "waiting_input" || raw === "stopping" ? raw : new Refusal("", "queued | starting | running | waiting_input | stopping", raw);
}

export type T_WorkRow = { readonly kind: T_WorkKind; readonly status: T_WorkStatus; readonly position: T_Count; readonly slot: T_Count; readonly title: T_Detail; readonly changed: T_Count; readonly fresh: T_CallFlag; readonly stop: T_CallFlag };

export function decodeWorkRow(raw: unknown): T_WorkRow | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["kind", "status", "position", "slot", "title", "changed", "fresh", "stop"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "kind")) return new Refusal("kind", "required");
  const v_kind = decodeWorkKind(raw["kind"]);
  if (v_kind instanceof Refusal) return v_kind.at("kind");
  if (!Object.hasOwn(raw, "status")) return new Refusal("status", "required");
  const v_status = decodeWorkStatus(raw["status"]);
  if (v_status instanceof Refusal) return v_status.at("status");
  if (!Object.hasOwn(raw, "position")) return new Refusal("position", "required");
  const v_position = decodeCount(raw["position"]);
  if (v_position instanceof Refusal) return v_position.at("position");
  if (!Object.hasOwn(raw, "slot")) return new Refusal("slot", "required");
  const v_slot = decodeCount(raw["slot"]);
  if (v_slot instanceof Refusal) return v_slot.at("slot");
  if (!Object.hasOwn(raw, "title")) return new Refusal("title", "required");
  const v_title = decodeDetail(raw["title"]);
  if (v_title instanceof Refusal) return v_title.at("title");
  if (!Object.hasOwn(raw, "changed")) return new Refusal("changed", "required");
  const v_changed = decodeCount(raw["changed"]);
  if (v_changed instanceof Refusal) return v_changed.at("changed");
  if (!Object.hasOwn(raw, "fresh")) return new Refusal("fresh", "required");
  const v_fresh = decodeCallFlag(raw["fresh"]);
  if (v_fresh instanceof Refusal) return v_fresh.at("fresh");
  if (!Object.hasOwn(raw, "stop")) return new Refusal("stop", "required");
  const v_stop = decodeCallFlag(raw["stop"]);
  if (v_stop instanceof Refusal) return v_stop.at("stop");
  return { kind: v_kind, status: v_status, position: v_position, slot: v_slot, title: v_title, changed: v_changed, fresh: v_fresh, stop: v_stop };
}

export type T_WorkRows = readonly T_WorkRow[];

export function decodeWorkRows(raw: unknown): T_WorkRows | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 256) return new Refusal("", "length <= 256", raw.length);
  const values = new Array<T_WorkRow>();
  for (const item of raw) {
    const value = decodeWorkRow(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_WorkList = { readonly worker: T_Detail; readonly position: T_Count; readonly background?: T_Count; readonly rows: T_WorkRows; readonly truncated: T_CallFlag };

export function decodeWorkList(raw: unknown): T_WorkList | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["worker", "position", "background", "rows", "truncated"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "worker")) return new Refusal("worker", "required");
  const v_worker = decodeDetail(raw["worker"]);
  if (v_worker instanceof Refusal) return v_worker.at("worker");
  if (!Object.hasOwn(raw, "position")) return new Refusal("position", "required");
  const v_position = decodeCount(raw["position"]);
  if (v_position instanceof Refusal) return v_position.at("position");
  const v_background = Object.hasOwn(raw, "background") ? decodeCount(raw["background"]) : undefined;
  if (v_background instanceof Refusal) return v_background.at("background");
  if (!Object.hasOwn(raw, "rows")) return new Refusal("rows", "required");
  const v_rows = decodeWorkRows(raw["rows"]);
  if (v_rows instanceof Refusal) return v_rows.at("rows");
  if (!Object.hasOwn(raw, "truncated")) return new Refusal("truncated", "required");
  const v_truncated = decodeCallFlag(raw["truncated"]);
  if (v_truncated instanceof Refusal) return v_truncated.at("truncated");
  return { worker: v_worker, position: v_position, ...(v_background === undefined ? {} : { background: v_background }), rows: v_rows, truncated: v_truncated };
}

export type T_WorkRead = { readonly session: T_Id };

export function decodeWorkRead(raw: unknown): T_WorkRead | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  return { session: v_session };
}

export type T_WorkStop = { readonly session: T_Id; readonly operation: T_Id; readonly worker: T_Detail; readonly position: T_Count; readonly slot: T_Count };

export function decodeWorkStop(raw: unknown): T_WorkStop | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "operation", "worker", "position", "slot"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "worker")) return new Refusal("worker", "required");
  const v_worker = decodeDetail(raw["worker"]);
  if (v_worker instanceof Refusal) return v_worker.at("worker");
  if (!Object.hasOwn(raw, "position")) return new Refusal("position", "required");
  const v_position = decodeCount(raw["position"]);
  if (v_position instanceof Refusal) return v_position.at("position");
  if (!Object.hasOwn(raw, "slot")) return new Refusal("slot", "required");
  const v_slot = decodeCount(raw["slot"]);
  if (v_slot instanceof Refusal) return v_slot.at("slot");
  return { session: v_session, operation: v_operation, worker: v_worker, position: v_position, slot: v_slot };
}
