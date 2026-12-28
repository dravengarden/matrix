// Generated from contract.tsp. Do not edit.
export * from "./contract.part6.generated.ts";
import { Refusal, record, refusal, newer, type T_TranscriptLimit, decodeTranscriptLimit, type T_LinkTimeout, decodeLinkTimeout, type T_LinkLevel, decodeLinkLevel, type T_Count, decodeCount, type T_Id, decodeId, type T_CallFlag, decodeCallFlag, array, type T_UploadDigest, decodeUploadDigest, type T_FileName, decodeFileName, type T_CommitRows, decodeCommitRows, type T_DraftMark, decodeDraftMark, type T_PinMeta, decodePinMeta, type T_PromptText, decodePromptText, type T_PinRows, decodePinRows, type T_DeliveryPolicy, decodeDeliveryPolicy, brand, type T_ResourceNumber, decodeResourceNumber, type T_ResourceName, decodeResourceName, type T_ExtensionResource, decodeExtensionResource, type T_Editing, decodeEditing, type T_LeaseAction, decodeLeaseAction, type T_Detail, decodeDetail, type T_Body, decodeBody, type T_CallResult, decodeCallResult, type T_CallStart, decodeCallStart, type T_Attachments, decodeAttachments, type T_DraftSchedule, decodeDraftSchedule, type T_Events, decodeEvents, type T_Erase, decodeErase, type T_Erased, decodeErased, type T_KeepFor, decodeKeepFor, type T_Gone, decodeGone, type T_GoneItems, decodeGoneItems, type T_DraftsGone, decodeDraftsGone, type T_KeptItems, decodeKeptItems } from "./contract.part6.generated.ts";


export type T_LinkStep = { readonly frames: T_TranscriptLimit; readonly timeout_ms: T_LinkTimeout };

export function decodeLinkStep(raw: unknown): T_LinkStep | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["frames", "timeout_ms"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "frames")) return new Refusal("frames", "required");
  const v_frames = decodeTranscriptLimit(raw["frames"]);
  if (v_frames instanceof Refusal) return v_frames.at("frames");
  if (!Object.hasOwn(raw, "timeout_ms")) return new Refusal("timeout_ms", "required");
  const v_timeout_ms = decodeLinkTimeout(raw["timeout_ms"]);
  if (v_timeout_ms instanceof Refusal) return v_timeout_ms.at("timeout_ms");
  return { frames: v_frames, timeout_ms: v_timeout_ms };
}

export type T_LinkTable = { readonly min: T_LinkLevel; readonly max: T_LinkLevel; readonly weak: T_LinkStep; readonly ordinary: T_LinkStep; readonly fast: T_LinkStep; readonly weak_ms: T_Count; readonly fast_ms: T_Count; readonly weak_bps: T_Count; readonly fast_bps: T_Count };

export function decodeLinkTable(raw: unknown): T_LinkTable | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["min", "max", "weak", "ordinary", "fast", "weak_ms", "fast_ms", "weak_bps", "fast_bps"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "min")) return new Refusal("min", "required");
  const v_min = decodeLinkLevel(raw["min"]);
  if (v_min instanceof Refusal) return v_min.at("min");
  if (!Object.hasOwn(raw, "max")) return new Refusal("max", "required");
  const v_max = decodeLinkLevel(raw["max"]);
  if (v_max instanceof Refusal) return v_max.at("max");
  if (!Object.hasOwn(raw, "weak")) return new Refusal("weak", "required");
  const v_weak = decodeLinkStep(raw["weak"]);
  if (v_weak instanceof Refusal) return v_weak.at("weak");
  if (!Object.hasOwn(raw, "ordinary")) return new Refusal("ordinary", "required");
  const v_ordinary = decodeLinkStep(raw["ordinary"]);
  if (v_ordinary instanceof Refusal) return v_ordinary.at("ordinary");
  if (!Object.hasOwn(raw, "fast")) return new Refusal("fast", "required");
  const v_fast = decodeLinkStep(raw["fast"]);
  if (v_fast instanceof Refusal) return v_fast.at("fast");
  if (!Object.hasOwn(raw, "weak_ms")) return new Refusal("weak_ms", "required");
  const v_weak_ms = decodeCount(raw["weak_ms"]);
  if (v_weak_ms instanceof Refusal) return v_weak_ms.at("weak_ms");
  if (!Object.hasOwn(raw, "fast_ms")) return new Refusal("fast_ms", "required");
  const v_fast_ms = decodeCount(raw["fast_ms"]);
  if (v_fast_ms instanceof Refusal) return v_fast_ms.at("fast_ms");
  if (!Object.hasOwn(raw, "weak_bps")) return new Refusal("weak_bps", "required");
  const v_weak_bps = decodeCount(raw["weak_bps"]);
  if (v_weak_bps instanceof Refusal) return v_weak_bps.at("weak_bps");
  if (!Object.hasOwn(raw, "fast_bps")) return new Refusal("fast_bps", "required");
  const v_fast_bps = decodeCount(raw["fast_bps"]);
  if (v_fast_bps instanceof Refusal) return v_fast_bps.at("fast_bps");
  return { min: v_min, max: v_max, weak: v_weak, ordinary: v_ordinary, fast: v_fast, weak_ms: v_weak_ms, fast_ms: v_fast_ms, weak_bps: v_weak_bps, fast_bps: v_fast_bps };
}

export type T_LinkedSource = { readonly session: T_Id; readonly before: T_Count; readonly available: T_CallFlag };

export function decodeLinkedSource(raw: unknown): T_LinkedSource | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "before", "available"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "before")) return new Refusal("before", "required");
  const v_before = decodeCount(raw["before"]);
  if (v_before instanceof Refusal) return v_before.at("before");
  if (!Object.hasOwn(raw, "available")) return new Refusal("available", "required");
  const v_available = decodeCallFlag(raw["available"]);
  if (v_available instanceof Refusal) return v_available.at("available");
  return { session: v_session, before: v_before, available: v_available };
}

export type T_SourceRows = readonly T_LinkedSource[];

export function decodeSourceRows(raw: unknown): T_SourceRows | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 32) return new Refusal("", "length <= 32", raw.length);
  const values = new Array<T_LinkedSource>();
  for (const item of raw) {
    const value = decodeLinkedSource(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_LinkedView = { readonly sources: T_SourceRows; readonly claimed: T_CallFlag };

export function decodeLinkedView(raw: unknown): T_LinkedView | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["sources", "claimed"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "sources")) return new Refusal("sources", "required");
  const v_sources = decodeSourceRows(raw["sources"]);
  if (v_sources instanceof Refusal) return v_sources.at("sources");
  if (!Object.hasOwn(raw, "claimed")) return new Refusal("claimed", "required");
  const v_claimed = decodeCallFlag(raw["claimed"]);
  if (v_claimed instanceof Refusal) return v_claimed.at("claimed");
  return { sources: v_sources, claimed: v_claimed };
}

export type T_LogAsk = { readonly session: T_Id; readonly after?: T_UploadDigest };

export function decodeLogAsk(raw: unknown): T_LogAsk | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "after"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  const v_after = Object.hasOwn(raw, "after") ? decodeUploadDigest(raw["after"]) : undefined;
  if (v_after instanceof Refusal) return v_after.at("after");
  return { session: v_session, ...(v_after === undefined ? {} : { after: v_after }) };
}

export type T_WorktreeHead = { readonly path: T_FileName; readonly head: T_UploadDigest; readonly branch?: T_FileName };

export function decodeWorktreeHead(raw: unknown): T_WorktreeHead | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["path", "head", "branch"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "path")) return new Refusal("path", "required");
  const v_path = decodeFileName(raw["path"]);
  if (v_path instanceof Refusal) return v_path.at("path");
  if (!Object.hasOwn(raw, "head")) return new Refusal("head", "required");
  const v_head = decodeUploadDigest(raw["head"]);
  if (v_head instanceof Refusal) return v_head.at("head");
  const v_branch = Object.hasOwn(raw, "branch") ? decodeFileName(raw["branch"]) : undefined;
  if (v_branch instanceof Refusal) return v_branch.at("branch");
  return { path: v_path, head: v_head, ...(v_branch === undefined ? {} : { branch: v_branch }) };
}

export type T_WorktreeHeads = readonly T_WorktreeHead[];

export function decodeWorktreeHeads(raw: unknown): T_WorktreeHeads | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 500) return new Refusal("", "length <= 500", raw.length);
  const values = new Array<T_WorktreeHead>();
  for (const item of raw) {
    const value = decodeWorktreeHead(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_LogPage = { readonly worktrees?: T_WorktreeHeads; readonly commits: T_CommitRows; readonly truncated: T_CallFlag; readonly head: T_UploadDigest; readonly branch?: T_FileName };

export function decodeLogPage(raw: unknown): T_LogPage | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["worktrees", "commits", "truncated", "head", "branch"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  const v_worktrees = Object.hasOwn(raw, "worktrees") ? decodeWorktreeHeads(raw["worktrees"]) : undefined;
  if (v_worktrees instanceof Refusal) return v_worktrees.at("worktrees");
  if (!Object.hasOwn(raw, "commits")) return new Refusal("commits", "required");
  const v_commits = decodeCommitRows(raw["commits"]);
  if (v_commits instanceof Refusal) return v_commits.at("commits");
  if (!Object.hasOwn(raw, "truncated")) return new Refusal("truncated", "required");
  const v_truncated = decodeCallFlag(raw["truncated"]);
  if (v_truncated instanceof Refusal) return v_truncated.at("truncated");
  if (!Object.hasOwn(raw, "head")) return new Refusal("head", "required");
  const v_head = decodeUploadDigest(raw["head"]);
  if (v_head instanceof Refusal) return v_head.at("head");
  const v_branch = Object.hasOwn(raw, "branch") ? decodeFileName(raw["branch"]) : undefined;
  if (v_branch instanceof Refusal) return v_branch.at("branch");
  return { ...(v_worktrees === undefined ? {} : { worktrees: v_worktrees }), commits: v_commits, truncated: v_truncated, head: v_head, ...(v_branch === undefined ? {} : { branch: v_branch }) };
}

export type T_MoveDraft = { readonly session: T_Id; readonly to_session: T_Id; readonly draft: T_DraftMark; readonly operation: T_Id };

export function decodeMoveDraft(raw: unknown): T_MoveDraft | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "to_session", "draft", "operation"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "to_session")) return new Refusal("to_session", "required");
  const v_to_session = decodeId(raw["to_session"]);
  if (v_to_session instanceof Refusal) return v_to_session.at("to_session");
  if (!Object.hasOwn(raw, "draft")) return new Refusal("draft", "required");
  const v_draft = decodeDraftMark(raw["draft"]);
  if (v_draft instanceof Refusal) return v_draft.at("draft");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  return { session: v_session, to_session: v_to_session, draft: v_draft, operation: v_operation };
}

export type T_Notice = { readonly session?: T_Id; readonly library?: T_CallFlag };

export function decodeNotice(raw: unknown): T_Notice | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "library"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  const v_session = Object.hasOwn(raw, "session") ? decodeId(raw["session"]) : undefined;
  if (v_session instanceof Refusal) return v_session.at("session");
  const v_library = Object.hasOwn(raw, "library") ? decodeCallFlag(raw["library"]) : undefined;
  if (v_library instanceof Refusal) return v_library.at("library");
  return { ...(v_session === undefined ? {} : { session: v_session }), ...(v_library === undefined ? {} : { library: v_library }) };
}

export type T_PatchAsk = { readonly session: T_Id; readonly oid: T_UploadDigest; readonly path: T_FileName };

export function decodePatchAsk(raw: unknown): T_PatchAsk | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "oid", "path"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "oid")) return new Refusal("oid", "required");
  const v_oid = decodeUploadDigest(raw["oid"]);
  if (v_oid instanceof Refusal) return v_oid.at("oid");
  if (!Object.hasOwn(raw, "path")) return new Refusal("path", "required");
  const v_path = decodeFileName(raw["path"]);
  if (v_path instanceof Refusal) return v_path.at("path");
  return { session: v_session, oid: v_oid, path: v_path };
}

export type T_VisibilityIds = readonly T_Id[];

export function decodeVisibilityIds(raw: unknown): T_VisibilityIds | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 100) return new Refusal("", "length <= 100", raw.length);
  const values = new Array<T_Id>();
  for (const item of raw) {
    const value = decodeId(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_PersonDismiss = { readonly session: T_Id; readonly operation: T_Id; readonly call_ids: T_VisibilityIds; readonly dismissed: T_CallFlag };

export function decodePersonDismiss(raw: unknown): T_PersonDismiss | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "operation", "call_ids", "dismissed"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "call_ids")) return new Refusal("call_ids", "required");
  const v_call_ids = decodeVisibilityIds(raw["call_ids"]);
  if (v_call_ids instanceof Refusal) return v_call_ids.at("call_ids");
  if (!Object.hasOwn(raw, "dismissed")) return new Refusal("dismissed", "required");
  const v_dismissed = decodeCallFlag(raw["dismissed"]);
  if (v_dismissed instanceof Refusal) return v_dismissed.at("dismissed");
  return { session: v_session, operation: v_operation, call_ids: v_call_ids, dismissed: v_dismissed };
}

export type T_PersonStop = { readonly session: T_Id; readonly call: T_Id; readonly operation: T_Id };

export function decodePersonStop(raw: unknown): T_PersonStop | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "call", "operation"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "call")) return new Refusal("call", "required");
  const v_call = decodeId(raw["call"]);
  if (v_call instanceof Refusal) return v_call.at("call");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  return { session: v_session, call: v_call, operation: v_operation };
}

export type T_PinDetail = { readonly doc: T_PinMeta; readonly text: T_PromptText };

export function decodePinDetail(raw: unknown): T_PinDetail | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["doc", "text"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "doc")) return new Refusal("doc", "required");
  const v_doc = decodePinMeta(raw["doc"]);
  if (v_doc instanceof Refusal) return v_doc.at("doc");
  if (!Object.hasOwn(raw, "text")) return new Refusal("text", "required");
  const v_text = decodePromptText(raw["text"]);
  if (v_text instanceof Refusal) return v_text.at("text");
  return { doc: v_doc, text: v_text };
}

export type T_PinList = { readonly docs: T_PinRows };

export function decodePinList(raw: unknown): T_PinList | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["docs"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "docs")) return new Refusal("docs", "required");
  const v_docs = decodePinRows(raw["docs"]);
  if (v_docs instanceof Refusal) return v_docs.at("docs");
  return { docs: v_docs };
}

export type T_PinMessage = { readonly session: T_Id; readonly first: T_Count; readonly last: T_Count };

export function decodePinMessage(raw: unknown): T_PinMessage | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "first", "last"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "first")) return new Refusal("first", "required");
  const v_first = decodeCount(raw["first"]);
  if (v_first instanceof Refusal) return v_first.at("first");
  if (!Object.hasOwn(raw, "last")) return new Refusal("last", "required");
  const v_last = decodeCount(raw["last"]);
  if (v_last instanceof Refusal) return v_last.at("last");
  return { session: v_session, first: v_first, last: v_last };
}

export type T_PinRead = { readonly id: T_Id };

export function decodePinRead(raw: unknown): T_PinRead | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["id"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "id")) return new Refusal("id", "required");
  const v_id = decodeId(raw["id"]);
  if (v_id instanceof Refusal) return v_id.at("id");
  return { id: v_id };
}

export type T_PolicyRequest = { readonly session: T_Id; readonly policy?: T_DeliveryPolicy };

export function decodePolicyRequest(raw: unknown): T_PolicyRequest | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "policy"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  const v_policy = Object.hasOwn(raw, "policy") ? decodeDeliveryPolicy(raw["policy"]) : undefined;
  if (v_policy instanceof Refusal) return v_policy.at("policy");
  return { session: v_session, ...(v_policy === undefined ? {} : { policy: v_policy }) };
}

export type T_PullAccount = string & { readonly [brand]: "Service.PullAccount" };

export function isPullAccount(raw: unknown): raw is T_PullAccount {
  return typeof raw === "string" && raw.isWellFormed() && /[^\p{White_Space}]/u.test(raw) && Array.from(raw).length <= 100;
}
export function makePullAccount(raw: unknown): T_PullAccount | Refusal {
  return isPullAccount(raw) ? raw : new Refusal("", "PullAccount", raw);
}

export function decodePullAccount(raw: unknown): T_PullAccount | Refusal {
  return makePullAccount(raw);
}

export type T_PullRelation = string & { readonly [brand]: "Service.PullRelation" };

export function isPullRelation(raw: unknown): raw is T_PullRelation {
  return typeof raw === "string" && raw.isWellFormed() && /[^\p{White_Space}]/u.test(raw) && Array.from(raw).length <= 32;
}
export function makePullRelation(raw: unknown): T_PullRelation | Refusal {
  return isPullRelation(raw) ? raw : new Refusal("", "PullRelation", raw);
}

export function decodePullRelation(raw: unknown): T_PullRelation | Refusal {
  return makePullRelation(raw);
}

export type T_PullState = string & { readonly [brand]: "Service.PullState" };

export function isPullState(raw: unknown): raw is T_PullState {
  return typeof raw === "string" && raw.isWellFormed() && /[^\p{White_Space}]/u.test(raw) && Array.from(raw).length <= 16;
}
export function makePullState(raw: unknown): T_PullState | Refusal {
  return isPullState(raw) ? raw : new Refusal("", "PullState", raw);
}

export function decodePullState(raw: unknown): T_PullState | Refusal {
  return makePullState(raw);
}

export type T_PullQuery = { readonly relation: T_PullRelation; readonly state: T_PullState; readonly current: T_CallFlag; readonly account?: T_PullAccount };

export function decodePullQuery(raw: unknown): T_PullQuery | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["relation", "state", "current", "account"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "relation")) return new Refusal("relation", "required");
  const v_relation = decodePullRelation(raw["relation"]);
  if (v_relation instanceof Refusal) return v_relation.at("relation");
  if (!Object.hasOwn(raw, "state")) return new Refusal("state", "required");
  const v_state = decodePullState(raw["state"]);
  if (v_state instanceof Refusal) return v_state.at("state");
  if (!Object.hasOwn(raw, "current")) return new Refusal("current", "required");
  const v_current = decodeCallFlag(raw["current"]);
  if (v_current instanceof Refusal) return v_current.at("current");
  const v_account = Object.hasOwn(raw, "account") ? decodePullAccount(raw["account"]) : undefined;
  if (v_account instanceof Refusal) return v_account.at("account");
  return { relation: v_relation, state: v_state, current: v_current, ...(v_account === undefined ? {} : { account: v_account }) };
}

export type T_PullName = string & { readonly [brand]: "Service.PullName" };

export function isPullName(raw: unknown): raw is T_PullName {
  return typeof raw === "string" && raw.isWellFormed() && /[^\p{White_Space}]/u.test(raw) && Array.from(raw).length <= 201;
}
export function makePullName(raw: unknown): T_PullName | Refusal {
  return isPullName(raw) ? raw : new Refusal("", "PullName", raw);
}

export function decodePullName(raw: unknown): T_PullName | Refusal {
  return makePullName(raw);
}

export type T_PullRead = { readonly repository_id?: T_ResourceNumber; readonly revision?: T_ResourceName; readonly repository?: T_PullName };

export function decodePullRead(raw: unknown): T_PullRead | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["repository_id", "revision", "repository"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  const v_repository_id = Object.hasOwn(raw, "repository_id") ? decodeResourceNumber(raw["repository_id"]) : undefined;
  if (v_repository_id instanceof Refusal) return v_repository_id.at("repository_id");
  const v_revision = Object.hasOwn(raw, "revision") ? decodeResourceName(raw["revision"]) : undefined;
  if (v_revision instanceof Refusal) return v_revision.at("revision");
  const v_repository = Object.hasOwn(raw, "repository") ? decodePullName(raw["repository"]) : undefined;
  if (v_repository instanceof Refusal) return v_repository.at("repository");
  return { ...(v_repository_id === undefined ? {} : { repository_id: v_repository_id }), ...(v_revision === undefined ? {} : { revision: v_revision }), ...(v_repository === undefined ? {} : { repository: v_repository }) };
}

export type T_PullAsk = { readonly session: T_Id; readonly resource: T_ExtensionResource; readonly discovery?: T_PullQuery; readonly review?: T_PullRead };

export function decodePullAsk(raw: unknown): T_PullAsk | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "resource", "discovery", "review"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "resource")) return new Refusal("resource", "required");
  const v_resource = decodeExtensionResource(raw["resource"]);
  if (v_resource instanceof Refusal) return v_resource.at("resource");
  const v_discovery = Object.hasOwn(raw, "discovery") ? decodePullQuery(raw["discovery"]) : undefined;
  if (v_discovery instanceof Refusal) return v_discovery.at("discovery");
  const v_review = Object.hasOwn(raw, "review") ? decodePullRead(raw["review"]) : undefined;
  if (v_review instanceof Refusal) return v_review.at("review");
  return { session: v_session, resource: v_resource, ...(v_discovery === undefined ? {} : { discovery: v_discovery }), ...(v_review === undefined ? {} : { review: v_review }) };
}

export type T_QueueLease = { readonly session: T_Id; readonly editing: T_Editing; readonly owner: T_Id; readonly action: T_LeaseAction };

export function decodeQueueLease(raw: unknown): T_QueueLease | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "editing", "owner", "action"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "editing")) return new Refusal("editing", "required");
  const v_editing = decodeEditing(raw["editing"]);
  if (v_editing instanceof Refusal) return v_editing.at("editing");
  if (!Object.hasOwn(raw, "owner")) return new Refusal("owner", "required");
  const v_owner = decodeId(raw["owner"]);
  if (v_owner instanceof Refusal) return v_owner.at("owner");
  if (!Object.hasOwn(raw, "action")) return new Refusal("action", "required");
  const v_action = decodeLeaseAction(raw["action"]);
  if (v_action instanceof Refusal) return v_action.at("action");
  return { session: v_session, editing: v_editing, owner: v_owner, action: v_action };
}

export type T_Retention = { readonly revision: T_Count; readonly days: T_Count };

export function decodeRetention(raw: unknown): T_Retention | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["revision", "days"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "revision")) return new Refusal("revision", "required");
  const v_revision = decodeCount(raw["revision"]);
  if (v_revision instanceof Refusal) return v_revision.at("revision");
  if (!Object.hasOwn(raw, "days")) return new Refusal("days", "required");
  const v_days = decodeCount(raw["days"]);
  if (v_days instanceof Refusal) return v_days.at("days");
  return { revision: v_revision, days: v_days };
}

export type T_ReviewFinding = { readonly severity: T_Id; readonly file: T_FileName; readonly line_start: T_Count; readonly line_end: T_Count; readonly title: T_Detail; readonly body: T_Body };

export function decodeReviewFinding(raw: unknown): T_ReviewFinding | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["severity", "file", "line_start", "line_end", "title", "body"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "severity")) return new Refusal("severity", "required");
  const v_severity = decodeId(raw["severity"]);
  if (v_severity instanceof Refusal) return v_severity.at("severity");
  if (!Object.hasOwn(raw, "file")) return new Refusal("file", "required");
  const v_file = decodeFileName(raw["file"]);
  if (v_file instanceof Refusal) return v_file.at("file");
  if (!Object.hasOwn(raw, "line_start")) return new Refusal("line_start", "required");
  const v_line_start = decodeCount(raw["line_start"]);
  if (v_line_start instanceof Refusal) return v_line_start.at("line_start");
  if (!Object.hasOwn(raw, "line_end")) return new Refusal("line_end", "required");
  const v_line_end = decodeCount(raw["line_end"]);
  if (v_line_end instanceof Refusal) return v_line_end.at("line_end");
  if (!Object.hasOwn(raw, "title")) return new Refusal("title", "required");
  const v_title = decodeDetail(raw["title"]);
  if (v_title instanceof Refusal) return v_title.at("title");
  if (!Object.hasOwn(raw, "body")) return new Refusal("body", "required");
  const v_body = decodeBody(raw["body"]);
  if (v_body instanceof Refusal) return v_body.at("body");
  return { severity: v_severity, file: v_file, line_start: v_line_start, line_end: v_line_end, title: v_title, body: v_body };
}

export type T_ReviewFindings = readonly T_ReviewFinding[];

export function decodeReviewFindings(raw: unknown): T_ReviewFindings | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 64) return new Refusal("", "length <= 64", raw.length);
  const values = new Array<T_ReviewFinding>();
  for (const item of raw) {
    const value = decodeReviewFinding(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_ReviewCompletion = { readonly review_complete: T_CallFlag; readonly verdict: T_Id; readonly summary: T_Body; readonly findings: T_ReviewFindings };

export function decodeReviewCompletion(raw: unknown): T_ReviewCompletion | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["review_complete", "verdict", "summary", "findings"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "review_complete")) return new Refusal("review_complete", "required");
  const v_review_complete = decodeCallFlag(raw["review_complete"]);
  if (v_review_complete instanceof Refusal) return v_review_complete.at("review_complete");
  if (!Object.hasOwn(raw, "verdict")) return new Refusal("verdict", "required");
  const v_verdict = decodeId(raw["verdict"]);
  if (v_verdict instanceof Refusal) return v_verdict.at("verdict");
  if (!Object.hasOwn(raw, "summary")) return new Refusal("summary", "required");
  const v_summary = decodeBody(raw["summary"]);
  if (v_summary instanceof Refusal) return v_summary.at("summary");
  if (!Object.hasOwn(raw, "findings")) return new Refusal("findings", "required");
  const v_findings = decodeReviewFindings(raw["findings"]);
  if (v_findings instanceof Refusal) return v_findings.at("findings");
  return { review_complete: v_review_complete, verdict: v_verdict, summary: v_summary, findings: v_findings };
}

export type T_ReviewRead = { readonly session: T_Id; readonly before?: T_Count; readonly result?: T_CallResult };

export function decodeReviewRead(raw: unknown): T_ReviewRead | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "before", "result"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  const v_before = Object.hasOwn(raw, "before") ? decodeCount(raw["before"]) : undefined;
  if (v_before instanceof Refusal) return v_before.at("before");
  const v_result = Object.hasOwn(raw, "result") ? decodeCallResult(raw["result"]) : undefined;
  if (v_result instanceof Refusal) return v_result.at("result");
  return { session: v_session, ...(v_before === undefined ? {} : { before: v_before }), ...(v_result === undefined ? {} : { result: v_result }) };
}

export type T_ReviewStart = { readonly session: T_Id; readonly operation: T_Id; readonly request: T_CallStart };

export function decodeReviewStart(raw: unknown): T_ReviewStart | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "operation", "request"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "request")) return new Refusal("request", "required");
  const v_request = decodeCallStart(raw["request"]);
  if (v_request instanceof Refusal) return v_request.at("request");
  return { session: v_session, operation: v_operation, request: v_request };
}

export type T_SelectedPaths = readonly T_FileName[];

export function decodeSelectedPaths(raw: unknown): T_SelectedPaths | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 1) return new Refusal("", "length <= 1", raw.length);
  const values = new Array<T_FileName>();
  for (const item of raw) {
    const value = decodeFileName(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_SelectionRequest = { readonly task?: T_Id; readonly root?: T_FileName; readonly base?: T_UploadDigest; readonly files: T_SelectedPaths; readonly focus?: T_Body; readonly provider?: T_Id; readonly notify?: T_CallFlag; readonly risk?: T_Id; readonly title?: T_Detail };

export function decodeSelectionRequest(raw: unknown): T_SelectionRequest | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["task", "root", "base", "files", "focus", "provider", "notify", "risk", "title"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  const v_task = Object.hasOwn(raw, "task") ? decodeId(raw["task"]) : undefined;
  if (v_task instanceof Refusal) return v_task.at("task");
  const v_root = Object.hasOwn(raw, "root") ? decodeFileName(raw["root"]) : undefined;
  if (v_root instanceof Refusal) return v_root.at("root");
  const v_base = Object.hasOwn(raw, "base") ? decodeUploadDigest(raw["base"]) : undefined;
  if (v_base instanceof Refusal) return v_base.at("base");
  if (!Object.hasOwn(raw, "files")) return new Refusal("files", "required");
  const v_files = decodeSelectedPaths(raw["files"]);
  if (v_files instanceof Refusal) return v_files.at("files");
  const v_focus = Object.hasOwn(raw, "focus") ? decodeBody(raw["focus"]) : undefined;
  if (v_focus instanceof Refusal) return v_focus.at("focus");
  const v_provider = Object.hasOwn(raw, "provider") ? decodeId(raw["provider"]) : undefined;
  if (v_provider instanceof Refusal) return v_provider.at("provider");
  const v_notify = Object.hasOwn(raw, "notify") ? decodeCallFlag(raw["notify"]) : undefined;
  if (v_notify instanceof Refusal) return v_notify.at("notify");
  const v_risk = Object.hasOwn(raw, "risk") ? decodeId(raw["risk"]) : undefined;
  if (v_risk instanceof Refusal) return v_risk.at("risk");
  const v_title = Object.hasOwn(raw, "title") ? decodeDetail(raw["title"]) : undefined;
  if (v_title instanceof Refusal) return v_title.at("title");
  return { ...(v_task === undefined ? {} : { task: v_task }), ...(v_root === undefined ? {} : { root: v_root }), ...(v_base === undefined ? {} : { base: v_base }), files: v_files, ...(v_focus === undefined ? {} : { focus: v_focus }), ...(v_provider === undefined ? {} : { provider: v_provider }), ...(v_notify === undefined ? {} : { notify: v_notify }), ...(v_risk === undefined ? {} : { risk: v_risk }), ...(v_title === undefined ? {} : { title: v_title }) };
}

export type T_SideAsk = { readonly session: T_Id; readonly operation: T_Id; readonly worker: T_Detail; readonly question: T_Body };

export function decodeSideAsk(raw: unknown): T_SideAsk | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "operation", "worker", "question"];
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
  if (!Object.hasOwn(raw, "question")) return new Refusal("question", "required");
  const v_question = decodeBody(raw["question"]);
  if (v_question instanceof Refusal) return v_question.at("question");
  return { session: v_session, operation: v_operation, worker: v_worker, question: v_question };
}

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

export type T_SideReply = { readonly state: T_SideState; readonly worker?: T_Detail; readonly operation?: T_Id; readonly question?: T_Body; readonly answer?: T_PromptText };

export function decodeSideReply(raw: unknown): T_SideReply | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["state", "worker", "operation", "question", "answer"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "state")) return new Refusal("state", "required");
  const v_state = decodeSideState(raw["state"]);
  if (v_state instanceof Refusal) return v_state.at("state");
  const v_worker = Object.hasOwn(raw, "worker") ? decodeDetail(raw["worker"]) : undefined;
  if (v_worker instanceof Refusal) return v_worker.at("worker");
  const v_operation = Object.hasOwn(raw, "operation") ? decodeId(raw["operation"]) : undefined;
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  const v_question = Object.hasOwn(raw, "question") ? decodeBody(raw["question"]) : undefined;
  if (v_question instanceof Refusal) return v_question.at("question");
  const v_answer = Object.hasOwn(raw, "answer") ? decodePromptText(raw["answer"]) : undefined;
  if (v_answer instanceof Refusal) return v_answer.at("answer");
  return { state: v_state, ...(v_worker === undefined ? {} : { worker: v_worker }), ...(v_operation === undefined ? {} : { operation: v_operation }), ...(v_question === undefined ? {} : { question: v_question }), ...(v_answer === undefined ? {} : { answer: v_answer }) };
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

export type T_Transcript = { readonly events: T_Events; readonly first: T_Count; readonly last: T_Count };

export function decodeTranscript(raw: unknown): T_Transcript | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["events", "first", "last"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "events")) return new Refusal("events", "required");
  const v_events = decodeEvents(raw["events"]);
  if (v_events instanceof Refusal) return v_events.at("events");
  if (!Object.hasOwn(raw, "first")) return new Refusal("first", "required");
  const v_first = decodeCount(raw["first"]);
  if (v_first instanceof Refusal) return v_first.at("first");
  if (!Object.hasOwn(raw, "last")) return new Refusal("last", "required");
  const v_last = decodeCount(raw["last"]);
  if (v_last instanceof Refusal) return v_last.at("last");
  return { events: v_events, first: v_first, last: v_last };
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
