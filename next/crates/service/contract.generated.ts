// Generated from contract.tsp. Do not edit.
export * from "./contract.part7.generated.ts";
import { Refusal, record, refusal, newer, type T_Id, decodeId, type T_DeliveryPolicy, decodeDeliveryPolicy, brand, type T_CallFlag, decodeCallFlag, type T_ResourceNumber, decodeResourceNumber, type T_ResourceName, decodeResourceName, type T_ExtensionResource, decodeExtensionResource, type T_Editing, decodeEditing, type T_LeaseAction, decodeLeaseAction, type T_Count, decodeCount, type T_FileName, decodeFileName, type T_Detail, decodeDetail, type T_Body, decodeBody, array, type T_CallResult, decodeCallResult, type T_CallStart, decodeCallStart, type T_FoundMessages, decodeFoundMessages, type T_UploadDigest, decodeUploadDigest, type T_AnswerInput, decodeAnswerInput, type T_PromptText, decodePromptText, type T_DraftMark, decodeDraftMark, type T_Attachments, decodeAttachments, type T_DraftSchedule, decodeDraftSchedule, type T_TranscriptLimit, decodeTranscriptLimit, type T_Erase, decodeErase, type T_Erased, decodeErased, type T_KeepFor, decodeKeepFor, type T_Gone, decodeGone, type T_GoneItems, decodeGoneItems, type T_DraftsGone, decodeDraftsGone, type T_KeptItems, decodeKeptItems, type T_FilePath, decodeFilePath, type T_VisibilityIds, decodeVisibilityIds } from "./contract.part7.generated.ts";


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
