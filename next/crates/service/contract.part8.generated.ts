// Generated from contract.tsp. Do not edit.
export * from "./contract.part7.generated.ts";
import { Refusal, record, refusal, newer, type T_WorktreeHeads, decodeWorktreeHeads, type T_CommitRows, decodeCommitRows, type T_CallFlag, decodeCallFlag, type T_UploadDigest, decodeUploadDigest, type T_FileName, decodeFileName, type T_Id, decodeId, type T_DraftMark, decodeDraftMark, type T_Count, decodeCount, array, type T_PinMeta, decodePinMeta, type T_PromptText, decodePromptText, type T_PinRows, decodePinRows, type T_DeliveryPolicy, decodeDeliveryPolicy, brand, type T_ResourceNumber, decodeResourceNumber, type T_ResourceName, decodeResourceName, type T_ExtensionResource, decodeExtensionResource, type T_Editing, decodeEditing, type T_LeaseAction, decodeLeaseAction, type T_Detail, decodeDetail, type T_Body, decodeBody, type T_CallResult, decodeCallResult, type T_CallStart, decodeCallStart, type T_FoundMessages, decodeFoundMessages, type T_AnswerInput, decodeAnswerInput, type T_BlockedAccounts, decodeBlockedAccounts, type T_Attachments, decodeAttachments, type T_DraftSchedule, decodeDraftSchedule, type T_TranscriptLimit, decodeTranscriptLimit } from "./contract.part7.generated.ts";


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

export type T_Notice = { readonly session?: T_Id; readonly library?: T_CallFlag; readonly beat?: T_CallFlag; readonly order?: T_Count };

export function decodeNotice(raw: unknown): T_Notice | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "library", "beat", "order"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  const v_session = Object.hasOwn(raw, "session") ? decodeId(raw["session"]) : undefined;
  if (v_session instanceof Refusal) return v_session.at("session");
  const v_library = Object.hasOwn(raw, "library") ? decodeCallFlag(raw["library"]) : undefined;
  if (v_library instanceof Refusal) return v_library.at("library");
  const v_beat = Object.hasOwn(raw, "beat") ? decodeCallFlag(raw["beat"]) : undefined;
  if (v_beat instanceof Refusal) return v_beat.at("beat");
  const v_order = Object.hasOwn(raw, "order") ? decodeCount(raw["order"]) : undefined;
  if (v_order instanceof Refusal) return v_order.at("order");
  return { ...(v_session === undefined ? {} : { session: v_session }), ...(v_library === undefined ? {} : { library: v_library }), ...(v_beat === undefined ? {} : { beat: v_beat }), ...(v_order === undefined ? {} : { order: v_order }) };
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

export type T_SearchResult = { readonly found: T_FoundMessages; readonly before?: T_Count };

export function decodeSearchResult(raw: unknown): T_SearchResult | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["found", "before"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "found")) return new Refusal("found", "required");
  const v_found = decodeFoundMessages(raw["found"]);
  if (v_found instanceof Refusal) return v_found.at("found");
  const v_before = Object.hasOwn(raw, "before") ? decodeCount(raw["before"]) : undefined;
  if (v_before instanceof Refusal) return v_before.at("before");
  return { found: v_found, ...(v_before === undefined ? {} : { before: v_before }) };
}

export type T_SearchText = string & { readonly [brand]: "Service.SearchText" };

export function isSearchText(raw: unknown): raw is T_SearchText {
  return typeof raw === "string" && raw.isWellFormed() && /[^\p{White_Space}]/u.test(raw) && Array.from(raw).length <= 256;
}
export function makeSearchText(raw: unknown): T_SearchText | Refusal {
  return isSearchText(raw) ? raw : new Refusal("", "SearchText", raw);
}

export function decodeSearchText(raw: unknown): T_SearchText | Refusal {
  return makeSearchText(raw);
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

export type T_SideExchange = { readonly question: T_AnswerInput; readonly answer: T_PromptText };

export function decodeSideExchange(raw: unknown): T_SideExchange | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["question", "answer"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "question")) return new Refusal("question", "required");
  const v_question = decodeAnswerInput(raw["question"]);
  if (v_question instanceof Refusal) return v_question.at("question");
  if (!Object.hasOwn(raw, "answer")) return new Refusal("answer", "required");
  const v_answer = decodePromptText(raw["answer"]);
  if (v_answer instanceof Refusal) return v_answer.at("answer");
  return { question: v_question, answer: v_answer };
}

export type T_SideHistory = readonly T_SideExchange[];

export function decodeSideHistory(raw: unknown): T_SideHistory | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 64) return new Refusal("", "length <= 64", raw.length);
  const values = new Array<T_SideExchange>();
  for (const item of raw) {
    const value = decodeSideExchange(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_SideAsk = { readonly session: T_Id; readonly operation: T_Id; readonly worker: T_Detail; readonly question: T_AnswerInput; readonly history?: T_SideHistory };

export function decodeSideAsk(raw: unknown): T_SideAsk | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "operation", "worker", "question", "history"];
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
  const v_question = decodeAnswerInput(raw["question"]);
  if (v_question instanceof Refusal) return v_question.at("question");
  const v_history = Object.hasOwn(raw, "history") ? decodeSideHistory(raw["history"]) : undefined;
  if (v_history instanceof Refusal) return v_history.at("history");
  return { session: v_session, operation: v_operation, worker: v_worker, question: v_question, ...(v_history === undefined ? {} : { history: v_history }) };
}

export type T_SideControl = { readonly session: T_Id; readonly operation: T_Id; readonly worker: T_Detail; readonly discard: T_CallFlag };

export function decodeSideControl(raw: unknown): T_SideControl | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "operation", "worker", "discard"];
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
  if (!Object.hasOwn(raw, "discard")) return new Refusal("discard", "required");
  const v_discard = decodeCallFlag(raw["discard"]);
  if (v_discard instanceof Refusal) return v_discard.at("discard");
  return { session: v_session, operation: v_operation, worker: v_worker, discard: v_discard };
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
