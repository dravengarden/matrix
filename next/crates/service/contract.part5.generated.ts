// Generated from contract.tsp. Do not edit.
export * from "./contract.part4.generated.ts";
import { Refusal, record, refusal, newer, type T_ShownFile, decodeShownFile, type T_CallAsks, decodeCallAsks, type T_Id, decodeId, type T_Count, decodeCount, type T_Broken, decodeBroken, type T_Updating, decodeUpdating, type T_SplitPlace, decodeSplitPlace, type T_Watching, decodeWatching, type T_Detail, decodeDetail, type T_CallFlag, decodeCallFlag, type T_AutoPolicy, decodeAutoPolicy, type T_AgentRef, decodeAgentRef, type T_UpdatePlan, decodeUpdatePlan, type T_CallView, decodeCallView, type T_SteerTarget, decodeSteerTarget, type T_DeliveryTarget, decodeDeliveryTarget, type T_SessionOptions, decodeSessionOptions, type T_FileName, decodeFileName, type T_Forked, decodeForked, type T_Again, decodeAgain, type T_HoldReasons, decodeHoldReasons, type T_Activity, decodeActivity, type T_UsageContext, decodeUsageContext, type T_Start, decodeStart, type T_InputIssue, decodeInputIssue, type T_WorkerView, decodeWorkerView, type T_Body, decodeBody, array, type T_Approval, decodeApproval, type T_Unknown, decodeUnknown, type T_HeldReason, decodeHeldReason, type T_Held, decodeHeld, type T_CallOrigin, decodeCallOrigin, type T_PromptText, decodePromptText, type T_Attachments, decodeAttachments, type T_StoppedQueue, decodeStoppedQueue, type T_RecordTag, decodeRecordTag, type T_PageCursor, decodePageCursor, type T_UploadDigest, decodeUploadDigest, type T_LookupResultTag, decodeLookupResultTag, type T_SessionInfo, decodeSessionInfo, type T_DraftPage, decodeDraftPage, type T_Stored, decodeStored, type T_ReplyPage, decodeReplyPage, type T_Accepted, decodeAccepted, type T_Problem, decodeProblem, type T_Request, decodeRequest, brand, type T_FrameText, decodeFrameText, type T_AskedSessions, decodeAskedSessions } from "./contract.part4.generated.ts";


export type T_Summary = { readonly shown?: T_ShownFile; readonly call_asks?: T_CallAsks; readonly task?: T_Id; readonly passive?: T_Count; readonly broken?: T_Broken; readonly updating?: T_Updating; readonly split_place?: T_SplitPlace; readonly background?: T_Count; readonly watching?: T_Watching; readonly review_model?: T_Id; readonly order?: T_Count; readonly automation?: T_Detail; readonly automation_state?: T_Id; readonly trash_root?: T_Count; readonly trash_kept?: T_CallFlag; readonly trash_kept_reason?: T_Detail; readonly trash_version?: T_Count; readonly trash_content?: T_Count; readonly trash_waited_ms?: T_Count; readonly policy_revision?: T_Count; readonly memory_notice?: T_Detail; readonly automatic?: T_AutoPolicy; readonly agent?: T_AgentRef; readonly update?: T_UpdatePlan; readonly login_scope?: T_Id; readonly handoff_version?: T_Count; readonly fork_account?: T_Id; readonly continued_from?: T_Id; readonly handoff_resumed?: T_CallFlag; readonly parent?: T_Id; readonly call?: T_CallView; readonly calls_open?: T_Count; readonly steer?: T_SteerTarget; readonly wrap?: T_DeliveryTarget; readonly options?: T_SessionOptions; readonly mode?: T_Id; readonly trashed_ms?: T_Count; readonly files?: T_CallFlag; readonly tree?: T_CallFlag; readonly folder?: T_FileName; readonly changes?: T_CallFlag; readonly repository?: T_CallFlag; readonly extensions?: T_CallFlag; readonly installs?: T_Count; readonly pulls?: T_CallFlag; readonly worktree?: T_FileName; readonly calls?: T_CallFlag; readonly commands?: T_Count; readonly muted?: T_CallFlag; readonly forked?: T_Forked; readonly paused?: T_CallFlag; readonly drafts?: T_Count; readonly clear?: T_CallFlag; readonly again?: T_Again; readonly holds?: T_HoldReasons; readonly title: T_Detail; readonly created_ms: T_Count; readonly changed_ms: T_Count; readonly last: T_Count; readonly activity: T_Activity; readonly approvals: T_Count; readonly questions: T_Count; readonly queued: T_Count; readonly context?: T_UsageContext; readonly session: T_Id; readonly provider: T_Id; readonly project?: T_Id; readonly start: T_Start; readonly issue?: T_InputIssue; readonly worker?: T_WorkerView };

export function decodeSummary(raw: unknown): T_Summary | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["shown", "call_asks", "task", "passive", "broken", "updating", "split_place", "background", "watching", "review_model", "order", "automation", "automation_state", "trash_root", "trash_kept", "trash_kept_reason", "trash_version", "trash_content", "trash_waited_ms", "policy_revision", "memory_notice", "automatic", "agent", "update", "login_scope", "handoff_version", "fork_account", "continued_from", "handoff_resumed", "parent", "call", "calls_open", "steer", "wrap", "options", "mode", "trashed_ms", "files", "tree", "folder", "changes", "repository", "extensions", "installs", "pulls", "worktree", "calls", "commands", "muted", "forked", "paused", "drafts", "clear", "again", "holds", "title", "created_ms", "changed_ms", "last", "activity", "approvals", "questions", "queued", "context", "session", "provider", "project", "start", "issue", "worker"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  const v_shown = Object.hasOwn(raw, "shown") ? decodeShownFile(raw["shown"]) : undefined;
  if (v_shown instanceof Refusal) return v_shown.at("shown");
  const v_call_asks = Object.hasOwn(raw, "call_asks") ? decodeCallAsks(raw["call_asks"]) : undefined;
  if (v_call_asks instanceof Refusal) return v_call_asks.at("call_asks");
  const v_task = Object.hasOwn(raw, "task") ? decodeId(raw["task"]) : undefined;
  if (v_task instanceof Refusal) return v_task.at("task");
  const v_passive = Object.hasOwn(raw, "passive") ? decodeCount(raw["passive"]) : undefined;
  if (v_passive instanceof Refusal) return v_passive.at("passive");
  const v_broken = Object.hasOwn(raw, "broken") ? decodeBroken(raw["broken"]) : undefined;
  if (v_broken instanceof Refusal) return v_broken.at("broken");
  const v_updating = Object.hasOwn(raw, "updating") ? decodeUpdating(raw["updating"]) : undefined;
  if (v_updating instanceof Refusal) return v_updating.at("updating");
  const v_split_place = Object.hasOwn(raw, "split_place") ? decodeSplitPlace(raw["split_place"]) : undefined;
  if (v_split_place instanceof Refusal) return v_split_place.at("split_place");
  const v_background = Object.hasOwn(raw, "background") ? decodeCount(raw["background"]) : undefined;
  if (v_background instanceof Refusal) return v_background.at("background");
  const v_watching = Object.hasOwn(raw, "watching") ? decodeWatching(raw["watching"]) : undefined;
  if (v_watching instanceof Refusal) return v_watching.at("watching");
  const v_review_model = Object.hasOwn(raw, "review_model") ? decodeId(raw["review_model"]) : undefined;
  if (v_review_model instanceof Refusal) return v_review_model.at("review_model");
  const v_order = Object.hasOwn(raw, "order") ? decodeCount(raw["order"]) : undefined;
  if (v_order instanceof Refusal) return v_order.at("order");
  const v_automation = Object.hasOwn(raw, "automation") ? decodeDetail(raw["automation"]) : undefined;
  if (v_automation instanceof Refusal) return v_automation.at("automation");
  const v_automation_state = Object.hasOwn(raw, "automation_state") ? decodeId(raw["automation_state"]) : undefined;
  if (v_automation_state instanceof Refusal) return v_automation_state.at("automation_state");
  const v_trash_root = Object.hasOwn(raw, "trash_root") ? decodeCount(raw["trash_root"]) : undefined;
  if (v_trash_root instanceof Refusal) return v_trash_root.at("trash_root");
  const v_trash_kept = Object.hasOwn(raw, "trash_kept") ? decodeCallFlag(raw["trash_kept"]) : undefined;
  if (v_trash_kept instanceof Refusal) return v_trash_kept.at("trash_kept");
  const v_trash_kept_reason = Object.hasOwn(raw, "trash_kept_reason") ? decodeDetail(raw["trash_kept_reason"]) : undefined;
  if (v_trash_kept_reason instanceof Refusal) return v_trash_kept_reason.at("trash_kept_reason");
  const v_trash_version = Object.hasOwn(raw, "trash_version") ? decodeCount(raw["trash_version"]) : undefined;
  if (v_trash_version instanceof Refusal) return v_trash_version.at("trash_version");
  const v_trash_content = Object.hasOwn(raw, "trash_content") ? decodeCount(raw["trash_content"]) : undefined;
  if (v_trash_content instanceof Refusal) return v_trash_content.at("trash_content");
  const v_trash_waited_ms = Object.hasOwn(raw, "trash_waited_ms") ? decodeCount(raw["trash_waited_ms"]) : undefined;
  if (v_trash_waited_ms instanceof Refusal) return v_trash_waited_ms.at("trash_waited_ms");
  const v_policy_revision = Object.hasOwn(raw, "policy_revision") ? decodeCount(raw["policy_revision"]) : undefined;
  if (v_policy_revision instanceof Refusal) return v_policy_revision.at("policy_revision");
  const v_memory_notice = Object.hasOwn(raw, "memory_notice") ? decodeDetail(raw["memory_notice"]) : undefined;
  if (v_memory_notice instanceof Refusal) return v_memory_notice.at("memory_notice");
  const v_automatic = Object.hasOwn(raw, "automatic") ? decodeAutoPolicy(raw["automatic"]) : undefined;
  if (v_automatic instanceof Refusal) return v_automatic.at("automatic");
  const v_agent = Object.hasOwn(raw, "agent") ? decodeAgentRef(raw["agent"]) : undefined;
  if (v_agent instanceof Refusal) return v_agent.at("agent");
  const v_update = Object.hasOwn(raw, "update") ? decodeUpdatePlan(raw["update"]) : undefined;
  if (v_update instanceof Refusal) return v_update.at("update");
  const v_login_scope = Object.hasOwn(raw, "login_scope") ? decodeId(raw["login_scope"]) : undefined;
  if (v_login_scope instanceof Refusal) return v_login_scope.at("login_scope");
  const v_handoff_version = Object.hasOwn(raw, "handoff_version") ? decodeCount(raw["handoff_version"]) : undefined;
  if (v_handoff_version instanceof Refusal) return v_handoff_version.at("handoff_version");
  const v_fork_account = Object.hasOwn(raw, "fork_account") ? decodeId(raw["fork_account"]) : undefined;
  if (v_fork_account instanceof Refusal) return v_fork_account.at("fork_account");
  const v_continued_from = Object.hasOwn(raw, "continued_from") ? decodeId(raw["continued_from"]) : undefined;
  if (v_continued_from instanceof Refusal) return v_continued_from.at("continued_from");
  const v_handoff_resumed = Object.hasOwn(raw, "handoff_resumed") ? decodeCallFlag(raw["handoff_resumed"]) : undefined;
  if (v_handoff_resumed instanceof Refusal) return v_handoff_resumed.at("handoff_resumed");
  const v_parent = Object.hasOwn(raw, "parent") ? decodeId(raw["parent"]) : undefined;
  if (v_parent instanceof Refusal) return v_parent.at("parent");
  const v_call = Object.hasOwn(raw, "call") ? decodeCallView(raw["call"]) : undefined;
  if (v_call instanceof Refusal) return v_call.at("call");
  const v_calls_open = Object.hasOwn(raw, "calls_open") ? decodeCount(raw["calls_open"]) : undefined;
  if (v_calls_open instanceof Refusal) return v_calls_open.at("calls_open");
  const v_steer = Object.hasOwn(raw, "steer") ? decodeSteerTarget(raw["steer"]) : undefined;
  if (v_steer instanceof Refusal) return v_steer.at("steer");
  const v_wrap = Object.hasOwn(raw, "wrap") ? decodeDeliveryTarget(raw["wrap"]) : undefined;
  if (v_wrap instanceof Refusal) return v_wrap.at("wrap");
  const v_options = Object.hasOwn(raw, "options") ? decodeSessionOptions(raw["options"]) : undefined;
  if (v_options instanceof Refusal) return v_options.at("options");
  const v_mode = Object.hasOwn(raw, "mode") ? decodeId(raw["mode"]) : undefined;
  if (v_mode instanceof Refusal) return v_mode.at("mode");
  const v_trashed_ms = Object.hasOwn(raw, "trashed_ms") ? decodeCount(raw["trashed_ms"]) : undefined;
  if (v_trashed_ms instanceof Refusal) return v_trashed_ms.at("trashed_ms");
  const v_files = Object.hasOwn(raw, "files") ? decodeCallFlag(raw["files"]) : undefined;
  if (v_files instanceof Refusal) return v_files.at("files");
  const v_tree = Object.hasOwn(raw, "tree") ? decodeCallFlag(raw["tree"]) : undefined;
  if (v_tree instanceof Refusal) return v_tree.at("tree");
  const v_folder = Object.hasOwn(raw, "folder") ? decodeFileName(raw["folder"]) : undefined;
  if (v_folder instanceof Refusal) return v_folder.at("folder");
  const v_changes = Object.hasOwn(raw, "changes") ? decodeCallFlag(raw["changes"]) : undefined;
  if (v_changes instanceof Refusal) return v_changes.at("changes");
  const v_repository = Object.hasOwn(raw, "repository") ? decodeCallFlag(raw["repository"]) : undefined;
  if (v_repository instanceof Refusal) return v_repository.at("repository");
  const v_extensions = Object.hasOwn(raw, "extensions") ? decodeCallFlag(raw["extensions"]) : undefined;
  if (v_extensions instanceof Refusal) return v_extensions.at("extensions");
  const v_installs = Object.hasOwn(raw, "installs") ? decodeCount(raw["installs"]) : undefined;
  if (v_installs instanceof Refusal) return v_installs.at("installs");
  const v_pulls = Object.hasOwn(raw, "pulls") ? decodeCallFlag(raw["pulls"]) : undefined;
  if (v_pulls instanceof Refusal) return v_pulls.at("pulls");
  const v_worktree = Object.hasOwn(raw, "worktree") ? decodeFileName(raw["worktree"]) : undefined;
  if (v_worktree instanceof Refusal) return v_worktree.at("worktree");
  const v_calls = Object.hasOwn(raw, "calls") ? decodeCallFlag(raw["calls"]) : undefined;
  if (v_calls instanceof Refusal) return v_calls.at("calls");
  const v_commands = Object.hasOwn(raw, "commands") ? decodeCount(raw["commands"]) : undefined;
  if (v_commands instanceof Refusal) return v_commands.at("commands");
  const v_muted = Object.hasOwn(raw, "muted") ? decodeCallFlag(raw["muted"]) : undefined;
  if (v_muted instanceof Refusal) return v_muted.at("muted");
  const v_forked = Object.hasOwn(raw, "forked") ? decodeForked(raw["forked"]) : undefined;
  if (v_forked instanceof Refusal) return v_forked.at("forked");
  const v_paused = Object.hasOwn(raw, "paused") ? decodeCallFlag(raw["paused"]) : undefined;
  if (v_paused instanceof Refusal) return v_paused.at("paused");
  const v_drafts = Object.hasOwn(raw, "drafts") ? decodeCount(raw["drafts"]) : undefined;
  if (v_drafts instanceof Refusal) return v_drafts.at("drafts");
  const v_clear = Object.hasOwn(raw, "clear") ? decodeCallFlag(raw["clear"]) : undefined;
  if (v_clear instanceof Refusal) return v_clear.at("clear");
  const v_again = Object.hasOwn(raw, "again") ? decodeAgain(raw["again"]) : undefined;
  if (v_again instanceof Refusal) return v_again.at("again");
  const v_holds = Object.hasOwn(raw, "holds") ? decodeHoldReasons(raw["holds"]) : undefined;
  if (v_holds instanceof Refusal) return v_holds.at("holds");
  if (!Object.hasOwn(raw, "title")) return new Refusal("title", "required");
  const v_title = decodeDetail(raw["title"]);
  if (v_title instanceof Refusal) return v_title.at("title");
  if (!Object.hasOwn(raw, "created_ms")) return new Refusal("created_ms", "required");
  const v_created_ms = decodeCount(raw["created_ms"]);
  if (v_created_ms instanceof Refusal) return v_created_ms.at("created_ms");
  if (!Object.hasOwn(raw, "changed_ms")) return new Refusal("changed_ms", "required");
  const v_changed_ms = decodeCount(raw["changed_ms"]);
  if (v_changed_ms instanceof Refusal) return v_changed_ms.at("changed_ms");
  if (!Object.hasOwn(raw, "last")) return new Refusal("last", "required");
  const v_last = decodeCount(raw["last"]);
  if (v_last instanceof Refusal) return v_last.at("last");
  if (!Object.hasOwn(raw, "activity")) return new Refusal("activity", "required");
  const v_activity = decodeActivity(raw["activity"]);
  if (v_activity instanceof Refusal) return v_activity.at("activity");
  if (!Object.hasOwn(raw, "approvals")) return new Refusal("approvals", "required");
  const v_approvals = decodeCount(raw["approvals"]);
  if (v_approvals instanceof Refusal) return v_approvals.at("approvals");
  if (!Object.hasOwn(raw, "questions")) return new Refusal("questions", "required");
  const v_questions = decodeCount(raw["questions"]);
  if (v_questions instanceof Refusal) return v_questions.at("questions");
  if (!Object.hasOwn(raw, "queued")) return new Refusal("queued", "required");
  const v_queued = decodeCount(raw["queued"]);
  if (v_queued instanceof Refusal) return v_queued.at("queued");
  const v_context = Object.hasOwn(raw, "context") ? decodeUsageContext(raw["context"]) : undefined;
  if (v_context instanceof Refusal) return v_context.at("context");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "provider")) return new Refusal("provider", "required");
  const v_provider = decodeId(raw["provider"]);
  if (v_provider instanceof Refusal) return v_provider.at("provider");
  const v_project = Object.hasOwn(raw, "project") ? decodeId(raw["project"]) : undefined;
  if (v_project instanceof Refusal) return v_project.at("project");
  if (!Object.hasOwn(raw, "start")) return new Refusal("start", "required");
  const v_start = decodeStart(raw["start"]);
  if (v_start instanceof Refusal) return v_start.at("start");
  const v_issue = Object.hasOwn(raw, "issue") ? decodeInputIssue(raw["issue"]) : undefined;
  if (v_issue instanceof Refusal) return v_issue.at("issue");
  const v_worker = Object.hasOwn(raw, "worker") ? decodeWorkerView(raw["worker"]) : undefined;
  if (v_worker instanceof Refusal) return v_worker.at("worker");
  return { ...(v_shown === undefined ? {} : { shown: v_shown }), ...(v_call_asks === undefined ? {} : { call_asks: v_call_asks }), ...(v_task === undefined ? {} : { task: v_task }), ...(v_passive === undefined ? {} : { passive: v_passive }), ...(v_broken === undefined ? {} : { broken: v_broken }), ...(v_updating === undefined ? {} : { updating: v_updating }), ...(v_split_place === undefined ? {} : { split_place: v_split_place }), ...(v_background === undefined ? {} : { background: v_background }), ...(v_watching === undefined ? {} : { watching: v_watching }), ...(v_review_model === undefined ? {} : { review_model: v_review_model }), ...(v_order === undefined ? {} : { order: v_order }), ...(v_automation === undefined ? {} : { automation: v_automation }), ...(v_automation_state === undefined ? {} : { automation_state: v_automation_state }), ...(v_trash_root === undefined ? {} : { trash_root: v_trash_root }), ...(v_trash_kept === undefined ? {} : { trash_kept: v_trash_kept }), ...(v_trash_kept_reason === undefined ? {} : { trash_kept_reason: v_trash_kept_reason }), ...(v_trash_version === undefined ? {} : { trash_version: v_trash_version }), ...(v_trash_content === undefined ? {} : { trash_content: v_trash_content }), ...(v_trash_waited_ms === undefined ? {} : { trash_waited_ms: v_trash_waited_ms }), ...(v_policy_revision === undefined ? {} : { policy_revision: v_policy_revision }), ...(v_memory_notice === undefined ? {} : { memory_notice: v_memory_notice }), ...(v_automatic === undefined ? {} : { automatic: v_automatic }), ...(v_agent === undefined ? {} : { agent: v_agent }), ...(v_update === undefined ? {} : { update: v_update }), ...(v_login_scope === undefined ? {} : { login_scope: v_login_scope }), ...(v_handoff_version === undefined ? {} : { handoff_version: v_handoff_version }), ...(v_fork_account === undefined ? {} : { fork_account: v_fork_account }), ...(v_continued_from === undefined ? {} : { continued_from: v_continued_from }), ...(v_handoff_resumed === undefined ? {} : { handoff_resumed: v_handoff_resumed }), ...(v_parent === undefined ? {} : { parent: v_parent }), ...(v_call === undefined ? {} : { call: v_call }), ...(v_calls_open === undefined ? {} : { calls_open: v_calls_open }), ...(v_steer === undefined ? {} : { steer: v_steer }), ...(v_wrap === undefined ? {} : { wrap: v_wrap }), ...(v_options === undefined ? {} : { options: v_options }), ...(v_mode === undefined ? {} : { mode: v_mode }), ...(v_trashed_ms === undefined ? {} : { trashed_ms: v_trashed_ms }), ...(v_files === undefined ? {} : { files: v_files }), ...(v_tree === undefined ? {} : { tree: v_tree }), ...(v_folder === undefined ? {} : { folder: v_folder }), ...(v_changes === undefined ? {} : { changes: v_changes }), ...(v_repository === undefined ? {} : { repository: v_repository }), ...(v_extensions === undefined ? {} : { extensions: v_extensions }), ...(v_installs === undefined ? {} : { installs: v_installs }), ...(v_pulls === undefined ? {} : { pulls: v_pulls }), ...(v_worktree === undefined ? {} : { worktree: v_worktree }), ...(v_calls === undefined ? {} : { calls: v_calls }), ...(v_commands === undefined ? {} : { commands: v_commands }), ...(v_muted === undefined ? {} : { muted: v_muted }), ...(v_forked === undefined ? {} : { forked: v_forked }), ...(v_paused === undefined ? {} : { paused: v_paused }), ...(v_drafts === undefined ? {} : { drafts: v_drafts }), ...(v_clear === undefined ? {} : { clear: v_clear }), ...(v_again === undefined ? {} : { again: v_again }), ...(v_holds === undefined ? {} : { holds: v_holds }), title: v_title, created_ms: v_created_ms, changed_ms: v_changed_ms, last: v_last, activity: v_activity, approvals: v_approvals, questions: v_questions, queued: v_queued, ...(v_context === undefined ? {} : { context: v_context }), session: v_session, provider: v_provider, ...(v_project === undefined ? {} : { project: v_project }), start: v_start, ...(v_issue === undefined ? {} : { issue: v_issue }), ...(v_worker === undefined ? {} : { worker: v_worker }) };
}

export type T_SteerState = "waiting" | "sending" | "taken" | "not_delivered" | "unclear";

export function decodeSteerState(raw: unknown): T_SteerState | Refusal {
  return raw === "waiting" || raw === "sending" || raw === "taken" || raw === "not_delivered" || raw === "unclear" ? raw : new Refusal("", "waiting | sending | taken | not_delivered | unclear", raw);
}

export type T_SteerView = { readonly operation: T_Id; readonly text: T_Body; readonly state: T_SteerState; readonly reason?: T_Detail; readonly from_session?: T_Id };

export function decodeSteerView(raw: unknown): T_SteerView | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["operation", "text", "state", "reason", "from_session"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "text")) return new Refusal("text", "required");
  const v_text = decodeBody(raw["text"]);
  if (v_text instanceof Refusal) return v_text.at("text");
  if (!Object.hasOwn(raw, "state")) return new Refusal("state", "required");
  const v_state = decodeSteerState(raw["state"]);
  if (v_state instanceof Refusal) return v_state.at("state");
  const v_reason = Object.hasOwn(raw, "reason") ? decodeDetail(raw["reason"]) : undefined;
  if (v_reason instanceof Refusal) return v_reason.at("reason");
  const v_from_session = Object.hasOwn(raw, "from_session") ? decodeId(raw["from_session"]) : undefined;
  if (v_from_session instanceof Refusal) return v_from_session.at("from_session");
  return { operation: v_operation, text: v_text, state: v_state, ...(v_reason === undefined ? {} : { reason: v_reason }), ...(v_from_session === undefined ? {} : { from_session: v_from_session }) };
}

export type T_Steers = readonly T_SteerView[];

export function decodeSteers(raw: unknown): T_Steers | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 128) return new Refusal("", "length <= 128", raw.length);
  const values = new Array<T_SteerView>();
  for (const item of raw) {
    const value = decodeSteerView(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_WaitingTag = "waiting";

export function decodeWaitingTag(raw: unknown): T_WaitingTag | Refusal {
  return raw === "waiting" ? raw : refusal;
}

export type T_QueuedTag = "queued";

export function decodeQueuedTag(raw: unknown): T_QueuedTag | Refusal {
  return raw === "queued" ? raw : refusal;
}

export type T_Queued = { readonly tag: T_QueuedTag };

export function decodeQueued(raw: unknown): T_Queued | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeQueuedTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  return { tag: v_tag };
}

export type T_UnavailableTag = "unavailable";

export function decodeUnavailableTag(raw: unknown): T_UnavailableTag | Refusal {
  return raw === "unavailable" ? raw : refusal;
}

export type T_Unavailable = { readonly tag: T_UnavailableTag; readonly reason: T_Detail };

export function decodeUnavailable(raw: unknown): T_Unavailable | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "reason"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeUnavailableTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "reason")) return new Refusal("reason", "required");
  const v_reason = decodeDetail(raw["reason"]);
  if (v_reason instanceof Refusal) return v_reason.at("reason");
  return { tag: v_tag, reason: v_reason };
}

export type T_Wait = T_Approval | T_Queued | T_Unknown | T_Unavailable;

export function decodeWait(raw: unknown): T_Wait | Refusal {
  if (!record(raw) || !Object.hasOwn(raw, "tag")) return refusal;
  switch (raw["tag"]) {
    case "approval": return decodeApproval(raw);
    case "queued": return decodeQueued(raw);
    case "unknown": return decodeUnknown(raw);
    case "unavailable": return decodeUnavailable(raw);
    default: return new Refusal("tag", "known variant", raw["tag"]);
  }
}

export type T_Waiting = { readonly tag: T_WaitingTag; readonly reason: T_Wait };

export function decodeWaiting(raw: unknown): T_Waiting | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "reason"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeWaitingTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "reason")) return new Refusal("reason", "required");
  const v_reason = decodeWait(raw["reason"]);
  if (v_reason instanceof Refusal) return v_reason.at("reason");
  return { tag: v_tag, reason: v_reason };
}

export type T_DeliveredTag = "delivered";

export function decodeDeliveredTag(raw: unknown): T_DeliveredTag | Refusal {
  return raw === "delivered" ? raw : refusal;
}

export type T_Delivered = { readonly tag: T_DeliveredTag; readonly reply: T_Body; readonly reference?: T_Detail };

export function decodeDelivered(raw: unknown): T_Delivered | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "reply", "reference"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeDeliveredTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "reply")) return new Refusal("reply", "required");
  const v_reply = decodeBody(raw["reply"]);
  if (v_reply instanceof Refusal) return v_reply.at("reply");
  const v_reference = Object.hasOwn(raw, "reference") ? decodeDetail(raw["reference"]) : undefined;
  if (v_reference instanceof Refusal) return v_reference.at("reference");
  return { tag: v_tag, reply: v_reply, ...(v_reference === undefined ? {} : { reference: v_reference }) };
}

export type T_KeptTag = "kept";

export function decodeKeptTag(raw: unknown): T_KeptTag | Refusal {
  return raw === "kept" ? raw : refusal;
}

export type T_Kept = { readonly tag: T_KeptTag; readonly reason: T_Detail };

export function decodeKept(raw: unknown): T_Kept | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "reason"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeKeptTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "reason")) return new Refusal("reason", "required");
  const v_reason = decodeDetail(raw["reason"]);
  if (v_reason instanceof Refusal) return v_reason.at("reason");
  return { tag: v_tag, reason: v_reason };
}

export type T_SendingTag = "sending";

export function decodeSendingTag(raw: unknown): T_SendingTag | Refusal {
  return raw === "sending" ? raw : refusal;
}

export type T_Sending = { readonly tag: T_SendingTag; readonly attempt_id: T_Id };

export function decodeSending(raw: unknown): T_Sending | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "attempt_id"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeSendingTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "attempt_id")) return new Refusal("attempt_id", "required");
  const v_attempt_id = decodeId(raw["attempt_id"]);
  if (v_attempt_id instanceof Refusal) return v_attempt_id.at("attempt_id");
  return { tag: v_tag, attempt_id: v_attempt_id };
}

export type T_RunningTag = "running";

export function decodeRunningTag(raw: unknown): T_RunningTag | Refusal {
  return raw === "running" ? raw : refusal;
}

export type T_Running = { readonly tag: T_RunningTag; readonly approval?: T_Approval };

export function decodeRunning(raw: unknown): T_Running | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "approval"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeRunningTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  const v_approval = Object.hasOwn(raw, "approval") ? decodeApproval(raw["approval"]) : undefined;
  if (v_approval instanceof Refusal) return v_approval.at("approval");
  return { tag: v_tag, ...(v_approval === undefined ? {} : { approval: v_approval }) };
}

export type T_EndedTag = "ended";

export function decodeEndedTag(raw: unknown): T_EndedTag | Refusal {
  return raw === "ended" ? raw : refusal;
}

export type T_Ended = { readonly tag: T_EndedTag; readonly reason: T_HeldReason };

export function decodeEnded(raw: unknown): T_Ended | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "reason"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeEndedTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "reason")) return new Refusal("reason", "required");
  const v_reason = decodeHeldReason(raw["reason"]);
  if (v_reason instanceof Refusal) return v_reason.at("reason");
  return { tag: v_tag, reason: v_reason };
}

export type T_Visible = T_Held | T_Waiting | T_Delivered | T_Kept | T_Sending | T_Running | T_Ended | T_Unknown;

export function decodeVisible(raw: unknown): T_Visible | Refusal {
  if (!record(raw) || !Object.hasOwn(raw, "tag")) return refusal;
  switch (raw["tag"]) {
    case "held": return decodeHeld(raw);
    case "waiting": return decodeWaiting(raw);
    case "delivered": return decodeDelivered(raw);
    case "kept": return decodeKept(raw);
    case "sending": return decodeSending(raw);
    case "running": return decodeRunning(raw);
    case "ended": return decodeEnded(raw);
    case "unknown": return decodeUnknown(raw);
    default: return new Refusal("tag", "known variant", raw["tag"]);
  }
}

export type T_Entry = { readonly origin?: T_CallOrigin; readonly from_session?: T_Id; readonly steers?: T_Steers; readonly prompt: T_Id; readonly text: T_PromptText; readonly content?: T_Attachments; readonly state: T_Visible; readonly moved?: T_CallFlag };

export function decodeEntry(raw: unknown): T_Entry | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["origin", "from_session", "steers", "prompt", "text", "content", "state", "moved"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  const v_origin = Object.hasOwn(raw, "origin") ? decodeCallOrigin(raw["origin"]) : undefined;
  if (v_origin instanceof Refusal) return v_origin.at("origin");
  const v_from_session = Object.hasOwn(raw, "from_session") ? decodeId(raw["from_session"]) : undefined;
  if (v_from_session instanceof Refusal) return v_from_session.at("from_session");
  const v_steers = Object.hasOwn(raw, "steers") ? decodeSteers(raw["steers"]) : undefined;
  if (v_steers instanceof Refusal) return v_steers.at("steers");
  if (!Object.hasOwn(raw, "prompt")) return new Refusal("prompt", "required");
  const v_prompt = decodeId(raw["prompt"]);
  if (v_prompt instanceof Refusal) return v_prompt.at("prompt");
  if (!Object.hasOwn(raw, "text")) return new Refusal("text", "required");
  const v_text = decodePromptText(raw["text"]);
  if (v_text instanceof Refusal) return v_text.at("text");
  const v_content = Object.hasOwn(raw, "content") ? decodeAttachments(raw["content"]) : undefined;
  if (v_content instanceof Refusal) return v_content.at("content");
  if (!Object.hasOwn(raw, "state")) return new Refusal("state", "required");
  const v_state = decodeVisible(raw["state"]);
  if (v_state instanceof Refusal) return v_state.at("state");
  const v_moved = Object.hasOwn(raw, "moved") ? decodeCallFlag(raw["moved"]) : undefined;
  if (v_moved instanceof Refusal) return v_moved.at("moved");
  return { ...(v_origin === undefined ? {} : { origin: v_origin }), ...(v_from_session === undefined ? {} : { from_session: v_from_session }), ...(v_steers === undefined ? {} : { steers: v_steers }), prompt: v_prompt, text: v_text, ...(v_content === undefined ? {} : { content: v_content }), state: v_state, ...(v_moved === undefined ? {} : { moved: v_moved }) };
}

export type T_Entries = readonly T_Entry[];

export function decodeEntries(raw: unknown): T_Entries | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 32) return new Refusal("", "length <= 32", raw.length);
  const values = new Array<T_Entry>();
  for (const item of raw) {
    const value = decodeEntry(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_Editing = { readonly id: T_Id; readonly token: T_Id };

export function decodeEditing(raw: unknown): T_Editing | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["id", "token"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "id")) return new Refusal("id", "required");
  const v_id = decodeId(raw["id"]);
  if (v_id instanceof Refusal) return v_id.at("id");
  if (!Object.hasOwn(raw, "token")) return new Refusal("token", "required");
  const v_token = decodeId(raw["token"]);
  if (v_token instanceof Refusal) return v_token.at("token");
  return { id: v_id, token: v_token };
}

export type T_QueueView = { readonly prompts: T_StoppedQueue; readonly editing?: T_Editing };

export function decodeQueueView(raw: unknown): T_QueueView | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["prompts", "editing"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "prompts")) return new Refusal("prompts", "required");
  const v_prompts = decodeStoppedQueue(raw["prompts"]);
  if (v_prompts instanceof Refusal) return v_prompts.at("prompts");
  const v_editing = Object.hasOwn(raw, "editing") ? decodeEditing(raw["editing"]) : undefined;
  if (v_editing instanceof Refusal) return v_editing.at("editing");
  return { prompts: v_prompts, ...(v_editing === undefined ? {} : { editing: v_editing }) };
}

export type T_RecordPage = { readonly tag: T_RecordTag; readonly summary: T_Summary; readonly items: T_Entries; readonly next?: T_PageCursor; readonly stopped_queue?: T_QueueView; readonly queue?: T_QueueView; readonly pause_mark?: T_UploadDigest };

export function decodeRecordPage(raw: unknown): T_RecordPage | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "summary", "items", "next", "stopped_queue", "queue", "pause_mark"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeRecordTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "summary")) return new Refusal("summary", "required");
  const v_summary = decodeSummary(raw["summary"]);
  if (v_summary instanceof Refusal) return v_summary.at("summary");
  if (!Object.hasOwn(raw, "items")) return new Refusal("items", "required");
  const v_items = decodeEntries(raw["items"]);
  if (v_items instanceof Refusal) return v_items.at("items");
  const v_next = Object.hasOwn(raw, "next") ? decodePageCursor(raw["next"]) : undefined;
  if (v_next instanceof Refusal) return v_next.at("next");
  const v_stopped_queue = Object.hasOwn(raw, "stopped_queue") ? decodeQueueView(raw["stopped_queue"]) : undefined;
  if (v_stopped_queue instanceof Refusal) return v_stopped_queue.at("stopped_queue");
  const v_queue = Object.hasOwn(raw, "queue") ? decodeQueueView(raw["queue"]) : undefined;
  if (v_queue instanceof Refusal) return v_queue.at("queue");
  const v_pause_mark = Object.hasOwn(raw, "pause_mark") ? decodeUploadDigest(raw["pause_mark"]) : undefined;
  if (v_pause_mark instanceof Refusal) return v_pause_mark.at("pause_mark");
  return { tag: v_tag, summary: v_summary, items: v_items, ...(v_next === undefined ? {} : { next: v_next }), ...(v_stopped_queue === undefined ? {} : { stopped_queue: v_stopped_queue }), ...(v_queue === undefined ? {} : { queue: v_queue }), ...(v_pause_mark === undefined ? {} : { pause_mark: v_pause_mark }) };
}

export type T_LookupResult = { readonly tag: T_LookupResultTag; readonly operation: T_Id; readonly record: T_RecordPage; readonly not_written?: T_Detail };

export function decodeLookupResult(raw: unknown): T_LookupResult | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "record", "not_written"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeLookupResultTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "record")) return new Refusal("record", "required");
  const v_record = decodeRecordPage(raw["record"]);
  if (v_record instanceof Refusal) return v_record.at("record");
  const v_not_written = Object.hasOwn(raw, "not_written") ? decodeDetail(raw["not_written"]) : undefined;
  if (v_not_written instanceof Refusal) return v_not_written.at("not_written");
  return { tag: v_tag, operation: v_operation, record: v_record, ...(v_not_written === undefined ? {} : { not_written: v_not_written }) };
}

export type T_ListingTag = "listing";

export function decodeListingTag(raw: unknown): T_ListingTag | Refusal {
  return raw === "listing" ? raw : refusal;
}

export type T_Sessions = readonly T_Summary[];

export function decodeSessions(raw: unknown): T_Sessions | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 200) return new Refusal("", "length <= 200", raw.length);
  const values = new Array<T_Summary>();
  for (const item of raw) {
    const value = decodeSummary(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_Listing = { readonly tag: T_ListingTag; readonly sessions: T_Sessions; readonly next?: T_PageCursor };

export function decodeListing(raw: unknown): T_Listing | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "sessions", "next"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeListingTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "sessions")) return new Refusal("sessions", "required");
  const v_sessions = decodeSessions(raw["sessions"]);
  if (v_sessions instanceof Refusal) return v_sessions.at("sessions");
  const v_next = Object.hasOwn(raw, "next") ? decodePageCursor(raw["next"]) : undefined;
  if (v_next instanceof Refusal) return v_next.at("next");
  return { tag: v_tag, sessions: v_sessions, ...(v_next === undefined ? {} : { next: v_next }) };
}

export type T_Response = T_SessionInfo | T_DraftPage | T_Stored | T_ReplyPage | T_Accepted | T_LookupResult | T_Listing | T_RecordPage | T_Problem;

export function decodeResponse(raw: unknown): T_Response | Refusal {
  if (!record(raw) || !Object.hasOwn(raw, "tag")) return refusal;
  switch (raw["tag"]) {
    case "info": return decodeSessionInfo(raw);
    case "drafts": return decodeDraftPage(raw);
    case "stored": return decodeStored(raw);
    case "reply": return decodeReplyPage(raw);
    case "accepted": return decodeAccepted(raw);
    case "lookup_result": return decodeLookupResult(raw);
    case "listing": return decodeListing(raw);
    case "record": return decodeRecordPage(raw);
    case "error": return decodeProblem(raw);
    default: return new Refusal("tag", "known variant", raw["tag"]);
  }
}

export type T_Contract = { readonly command: T_Request; readonly state: T_Response };

export function decodeContract(raw: unknown): T_Contract | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["command", "state"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "command")) return new Refusal("command", "required");
  const v_command = decodeRequest(raw["command"]);
  if (v_command instanceof Refusal) return v_command.at("command");
  if (!Object.hasOwn(raw, "state")) return new Refusal("state", "required");
  const v_state = decodeResponse(raw["state"]);
  if (v_state instanceof Refusal) return v_state.at("state");
  return { command: v_command, state: v_state };
}

export type T_DefaultField = "project" | "machine" | "runtime_machine" | "default_agent_id" | "provider" | "preset" | "review_directory" | "language_servers";

export function decodeDefaultField(raw: unknown): T_DefaultField | Refusal {
  return raw === "project" || raw === "machine" || raw === "runtime_machine" || raw === "default_agent_id" || raw === "provider" || raw === "preset" || raw === "review_directory" || raw === "language_servers" ? raw : new Refusal("", "project | machine | runtime_machine | default_agent_id | provider | preset | review_directory | language_servers", raw);
}

export type T_DefaultText = string & { readonly [brand]: "Service.DefaultText" };

export function isDefaultText(raw: unknown): raw is T_DefaultText {
  return typeof raw === "string" && raw.isWellFormed() && /[^\p{White_Space}]/u.test(raw) && Array.from(raw).length <= 1024;
}
export function makeDefaultText(raw: unknown): T_DefaultText | Refusal {
  return isDefaultText(raw) ? raw : new Refusal("", "DefaultText", raw);
}

export function decodeDefaultText(raw: unknown): T_DefaultText | Refusal {
  return makeDefaultText(raw);
}

export type T_DelegatedWatch = { readonly child: T_Id; readonly prompt: T_Id; readonly created: T_CallFlag; readonly running: T_CallFlag; readonly offline: T_CallFlag; readonly started: T_Count; readonly task?: T_Id; readonly idle_told?: T_Count };

export function decodeDelegatedWatch(raw: unknown): T_DelegatedWatch | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["child", "prompt", "created", "running", "offline", "started", "task", "idle_told"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "child")) return new Refusal("child", "required");
  const v_child = decodeId(raw["child"]);
  if (v_child instanceof Refusal) return v_child.at("child");
  if (!Object.hasOwn(raw, "prompt")) return new Refusal("prompt", "required");
  const v_prompt = decodeId(raw["prompt"]);
  if (v_prompt instanceof Refusal) return v_prompt.at("prompt");
  if (!Object.hasOwn(raw, "created")) return new Refusal("created", "required");
  const v_created = decodeCallFlag(raw["created"]);
  if (v_created instanceof Refusal) return v_created.at("created");
  if (!Object.hasOwn(raw, "running")) return new Refusal("running", "required");
  const v_running = decodeCallFlag(raw["running"]);
  if (v_running instanceof Refusal) return v_running.at("running");
  if (!Object.hasOwn(raw, "offline")) return new Refusal("offline", "required");
  const v_offline = decodeCallFlag(raw["offline"]);
  if (v_offline instanceof Refusal) return v_offline.at("offline");
  if (!Object.hasOwn(raw, "started")) return new Refusal("started", "required");
  const v_started = decodeCount(raw["started"]);
  if (v_started instanceof Refusal) return v_started.at("started");
  const v_task = Object.hasOwn(raw, "task") ? decodeId(raw["task"]) : undefined;
  if (v_task instanceof Refusal) return v_task.at("task");
  const v_idle_told = Object.hasOwn(raw, "idle_told") ? decodeCount(raw["idle_told"]) : undefined;
  if (v_idle_told instanceof Refusal) return v_idle_told.at("idle_told");
  return { child: v_child, prompt: v_prompt, created: v_created, running: v_running, offline: v_offline, started: v_started, ...(v_task === undefined ? {} : { task: v_task }), ...(v_idle_told === undefined ? {} : { idle_told: v_idle_told }) };
}

export type T_DelegatedWatches = readonly T_DelegatedWatch[];

export function decodeDelegatedWatches(raw: unknown): T_DelegatedWatches | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 256) return new Refusal("", "length <= 256", raw.length);
  const values = new Array<T_DelegatedWatch>();
  for (const item of raw) {
    const value = decodeDelegatedWatch(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_DelegatedInput = { readonly child: T_Id; readonly request: T_Id; readonly position: T_Count; readonly since: T_Count; readonly frame?: T_FrameText };

export function decodeDelegatedInput(raw: unknown): T_DelegatedInput | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["child", "request", "position", "since", "frame"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "child")) return new Refusal("child", "required");
  const v_child = decodeId(raw["child"]);
  if (v_child instanceof Refusal) return v_child.at("child");
  if (!Object.hasOwn(raw, "request")) return new Refusal("request", "required");
  const v_request = decodeId(raw["request"]);
  if (v_request instanceof Refusal) return v_request.at("request");
  if (!Object.hasOwn(raw, "position")) return new Refusal("position", "required");
  const v_position = decodeCount(raw["position"]);
  if (v_position instanceof Refusal) return v_position.at("position");
  if (!Object.hasOwn(raw, "since")) return new Refusal("since", "required");
  const v_since = decodeCount(raw["since"]);
  if (v_since instanceof Refusal) return v_since.at("since");
  const v_frame = Object.hasOwn(raw, "frame") ? decodeFrameText(raw["frame"]) : undefined;
  if (v_frame instanceof Refusal) return v_frame.at("frame");
  return { child: v_child, request: v_request, position: v_position, since: v_since, ...(v_frame === undefined ? {} : { frame: v_frame }) };
}

export type T_DelegatedInputs = readonly T_DelegatedInput[];

export function decodeDelegatedInputs(raw: unknown): T_DelegatedInputs | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 64) return new Refusal("", "length <= 64", raw.length);
  const values = new Array<T_DelegatedInput>();
  for (const item of raw) {
    const value = decodeDelegatedInput(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_Delegated = { readonly watches: T_DelegatedWatches; readonly inputs: T_DelegatedInputs };

export function decodeDelegated(raw: unknown): T_Delegated | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["watches", "inputs"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "watches")) return new Refusal("watches", "required");
  const v_watches = decodeDelegatedWatches(raw["watches"]);
  if (v_watches instanceof Refusal) return v_watches.at("watches");
  if (!Object.hasOwn(raw, "inputs")) return new Refusal("inputs", "required");
  const v_inputs = decodeDelegatedInputs(raw["inputs"]);
  if (v_inputs instanceof Refusal) return v_inputs.at("inputs");
  return { watches: v_watches, inputs: v_inputs };
}

export type T_DelegatedAsk = { readonly session: T_Id; readonly children: T_AskedSessions };

export function decodeDelegatedAsk(raw: unknown): T_DelegatedAsk | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "children"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "children")) return new Refusal("children", "required");
  const v_children = decodeAskedSessions(raw["children"]);
  if (v_children instanceof Refusal) return v_children.at("children");
  return { session: v_session, children: v_children };
}

export type T_DeliveryMode = "steer" | "tool_boundary" | "next_turn";

export function decodeDeliveryMode(raw: unknown): T_DeliveryMode | Refusal {
  return raw === "steer" || raw === "tool_boundary" || raw === "next_turn" ? raw : new Refusal("", "steer | tool_boundary | next_turn", raw);
}

export type T_DeliveryPolicy = { readonly mode: T_DeliveryMode; readonly revision: T_Count };

export function decodeDeliveryPolicy(raw: unknown): T_DeliveryPolicy | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["mode", "revision"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "mode")) return new Refusal("mode", "required");
  const v_mode = decodeDeliveryMode(raw["mode"]);
  if (v_mode instanceof Refusal) return v_mode.at("mode");
  if (!Object.hasOwn(raw, "revision")) return new Refusal("revision", "required");
  const v_revision = decodeCount(raw["revision"]);
  if (v_revision instanceof Refusal) return v_revision.at("revision");
  return { mode: v_mode, revision: v_revision };
}

export type T_DiffAsk = { readonly session: T_Id; readonly path: T_FileName; readonly old?: T_FileName; readonly base: T_CallFlag; readonly context: T_Count; readonly whitespace: T_CallFlag };

export function decodeDiffAsk(raw: unknown): T_DiffAsk | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "path", "old", "base", "context", "whitespace"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "path")) return new Refusal("path", "required");
  const v_path = decodeFileName(raw["path"]);
  if (v_path instanceof Refusal) return v_path.at("path");
  const v_old = Object.hasOwn(raw, "old") ? decodeFileName(raw["old"]) : undefined;
  if (v_old instanceof Refusal) return v_old.at("old");
  if (!Object.hasOwn(raw, "base")) return new Refusal("base", "required");
  const v_base = decodeCallFlag(raw["base"]);
  if (v_base instanceof Refusal) return v_base.at("base");
  if (!Object.hasOwn(raw, "context")) return new Refusal("context", "required");
  const v_context = decodeCount(raw["context"]);
  if (v_context instanceof Refusal) return v_context.at("context");
  if (!Object.hasOwn(raw, "whitespace")) return new Refusal("whitespace", "required");
  const v_whitespace = decodeCallFlag(raw["whitespace"]);
  if (v_whitespace instanceof Refusal) return v_whitespace.at("whitespace");
  return { session: v_session, path: v_path, ...(v_old === undefined ? {} : { old: v_old }), base: v_base, context: v_context, whitespace: v_whitespace };
}

export type T_Presentation = { readonly path: T_FileName; readonly revision: T_Detail; readonly summary?: T_Body; readonly agent_title: T_CallFlag; readonly feedback: T_CallFlag };

export function decodePresentation(raw: unknown): T_Presentation | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["path", "revision", "summary", "agent_title", "feedback"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "path")) return new Refusal("path", "required");
  const v_path = decodeFileName(raw["path"]);
  if (v_path instanceof Refusal) return v_path.at("path");
  if (!Object.hasOwn(raw, "revision")) return new Refusal("revision", "required");
  const v_revision = decodeDetail(raw["revision"]);
  if (v_revision instanceof Refusal) return v_revision.at("revision");
  const v_summary = Object.hasOwn(raw, "summary") ? decodeBody(raw["summary"]) : undefined;
  if (v_summary instanceof Refusal) return v_summary.at("summary");
  if (!Object.hasOwn(raw, "agent_title")) return new Refusal("agent_title", "required");
  const v_agent_title = decodeCallFlag(raw["agent_title"]);
  if (v_agent_title instanceof Refusal) return v_agent_title.at("agent_title");
  if (!Object.hasOwn(raw, "feedback")) return new Refusal("feedback", "required");
  const v_feedback = decodeCallFlag(raw["feedback"]);
  if (v_feedback instanceof Refusal) return v_feedback.at("feedback");
  return { path: v_path, revision: v_revision, ...(v_summary === undefined ? {} : { summary: v_summary }), agent_title: v_agent_title, feedback: v_feedback };
}
