// Generated from contract.tsp. Do not edit.
export * from "./contract.part5.generated.ts";
import { Refusal, array, type T_Folder, decodeFolder, record, refusal, newer, type T_Id, decodeId, type T_PlacedSessions, decodePlacedSessions, type T_Count, decodeCount, type T_RowKeys, decodeRowKeys, type T_PromptText, decodePromptText, type T_ForkTarget, decodeForkTarget, type T_LinkedSources, decodeLinkedSources, type T_CallFlag, decodeCallFlag, brand, type T_UploadDigest, decodeUploadDigest, type T_FileName, decodeFileName, type T_CommitRows, decodeCommitRows, type T_DraftMark, decodeDraftMark, type T_PinMeta, decodePinMeta, type T_PinRows, decodePinRows, type T_ResourceNumber, decodeResourceNumber, type T_ResourceName, decodeResourceName, type T_ExtensionResource, decodeExtensionResource, type T_Detail, decodeDetail, type T_Body, decodeBody, type T_CallResult, decodeCallResult, type T_CallStart, decodeCallStart } from "./contract.part5.generated.ts";


export type T_FolderList = readonly T_Folder[];

export function decodeFolderList(raw: unknown): T_FolderList | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 256) return new Refusal("", "length <= 256", raw.length);
  const values = new Array<T_Folder>();
  for (const item of raw) {
    const value = decodeFolder(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_FolderPlace = { readonly session: T_Id; readonly folder?: T_Id };

export function decodeFolderPlace(raw: unknown): T_FolderPlace | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "folder"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  const v_folder = Object.hasOwn(raw, "folder") ? decodeId(raw["folder"]) : undefined;
  if (v_folder instanceof Refusal) return v_folder.at("folder");
  return { session: v_session, ...(v_folder === undefined ? {} : { folder: v_folder }) };
}

export type T_FolderPlaces = readonly T_FolderPlace[];

export function decodeFolderPlaces(raw: unknown): T_FolderPlaces | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 4096) return new Refusal("", "length <= 4096", raw.length);
  const values = new Array<T_FolderPlace>();
  for (const item of raw) {
    const value = decodeFolderPlace(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_Folders = { readonly detached?: T_PlacedSessions; readonly revision: T_Count; readonly folders: T_FolderList; readonly places: T_FolderPlaces; readonly sessions: T_RowKeys; readonly rows: T_RowKeys };

export function decodeFolders(raw: unknown): T_Folders | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["detached", "revision", "folders", "places", "sessions", "rows"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  const v_detached = Object.hasOwn(raw, "detached") ? decodePlacedSessions(raw["detached"]) : undefined;
  if (v_detached instanceof Refusal) return v_detached.at("detached");
  if (!Object.hasOwn(raw, "revision")) return new Refusal("revision", "required");
  const v_revision = decodeCount(raw["revision"]);
  if (v_revision instanceof Refusal) return v_revision.at("revision");
  if (!Object.hasOwn(raw, "folders")) return new Refusal("folders", "required");
  const v_folders = decodeFolderList(raw["folders"]);
  if (v_folders instanceof Refusal) return v_folders.at("folders");
  if (!Object.hasOwn(raw, "places")) return new Refusal("places", "required");
  const v_places = decodeFolderPlaces(raw["places"]);
  if (v_places instanceof Refusal) return v_places.at("places");
  if (!Object.hasOwn(raw, "sessions")) return new Refusal("sessions", "required");
  const v_sessions = decodeRowKeys(raw["sessions"]);
  if (v_sessions instanceof Refusal) return v_sessions.at("sessions");
  if (!Object.hasOwn(raw, "rows")) return new Refusal("rows", "required");
  const v_rows = decodeRowKeys(raw["rows"]);
  if (v_rows instanceof Refusal) return v_rows.at("rows");
  return { ...(v_detached === undefined ? {} : { detached: v_detached }), revision: v_revision, folders: v_folders, places: v_places, sessions: v_sessions, rows: v_rows };
}

export type T_HandoffAction = "read" | "stage" | "send" | "resume";

export function decodeHandoffAction(raw: unknown): T_HandoffAction | Refusal {
  return raw === "read" || raw === "stage" || raw === "send" || raw === "resume" ? raw : new Refusal("", "read | stage | send | resume", raw);
}

export type T_Handoff = { readonly session: T_Id; readonly action: T_HandoffAction; readonly revision?: T_Count; readonly operation?: T_Id; readonly text?: T_PromptText; readonly target?: T_ForkTarget; readonly machine?: T_Id; readonly sources?: T_LinkedSources };

export function decodeHandoff(raw: unknown): T_Handoff | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "action", "revision", "operation", "text", "target", "machine", "sources"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "action")) return new Refusal("action", "required");
  const v_action = decodeHandoffAction(raw["action"]);
  if (v_action instanceof Refusal) return v_action.at("action");
  const v_revision = Object.hasOwn(raw, "revision") ? decodeCount(raw["revision"]) : undefined;
  if (v_revision instanceof Refusal) return v_revision.at("revision");
  const v_operation = Object.hasOwn(raw, "operation") ? decodeId(raw["operation"]) : undefined;
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  const v_text = Object.hasOwn(raw, "text") ? decodePromptText(raw["text"]) : undefined;
  if (v_text instanceof Refusal) return v_text.at("text");
  const v_target = Object.hasOwn(raw, "target") ? decodeForkTarget(raw["target"]) : undefined;
  if (v_target instanceof Refusal) return v_target.at("target");
  const v_machine = Object.hasOwn(raw, "machine") ? decodeId(raw["machine"]) : undefined;
  if (v_machine instanceof Refusal) return v_machine.at("machine");
  const v_sources = Object.hasOwn(raw, "sources") ? decodeLinkedSources(raw["sources"]) : undefined;
  if (v_sources instanceof Refusal) return v_sources.at("sources");
  return { session: v_session, action: v_action, ...(v_revision === undefined ? {} : { revision: v_revision }), ...(v_operation === undefined ? {} : { operation: v_operation }), ...(v_text === undefined ? {} : { text: v_text }), ...(v_target === undefined ? {} : { target: v_target }), ...(v_machine === undefined ? {} : { machine: v_machine }), ...(v_sources === undefined ? {} : { sources: v_sources }) };
}

export type T_HandoffView = { readonly available: T_LinkedSources; readonly revision: T_Count; readonly applied: T_Count; readonly target?: T_ForkTarget; readonly machine?: T_Id; readonly sources: T_LinkedSources; readonly operation?: T_Id; readonly destination?: T_Id; readonly resumed: T_CallFlag };

export function decodeHandoffView(raw: unknown): T_HandoffView | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["available", "revision", "applied", "target", "machine", "sources", "operation", "destination", "resumed"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "available")) return new Refusal("available", "required");
  const v_available = decodeLinkedSources(raw["available"]);
  if (v_available instanceof Refusal) return v_available.at("available");
  if (!Object.hasOwn(raw, "revision")) return new Refusal("revision", "required");
  const v_revision = decodeCount(raw["revision"]);
  if (v_revision instanceof Refusal) return v_revision.at("revision");
  if (!Object.hasOwn(raw, "applied")) return new Refusal("applied", "required");
  const v_applied = decodeCount(raw["applied"]);
  if (v_applied instanceof Refusal) return v_applied.at("applied");
  const v_target = Object.hasOwn(raw, "target") ? decodeForkTarget(raw["target"]) : undefined;
  if (v_target instanceof Refusal) return v_target.at("target");
  const v_machine = Object.hasOwn(raw, "machine") ? decodeId(raw["machine"]) : undefined;
  if (v_machine instanceof Refusal) return v_machine.at("machine");
  if (!Object.hasOwn(raw, "sources")) return new Refusal("sources", "required");
  const v_sources = decodeLinkedSources(raw["sources"]);
  if (v_sources instanceof Refusal) return v_sources.at("sources");
  const v_operation = Object.hasOwn(raw, "operation") ? decodeId(raw["operation"]) : undefined;
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  const v_destination = Object.hasOwn(raw, "destination") ? decodeId(raw["destination"]) : undefined;
  if (v_destination instanceof Refusal) return v_destination.at("destination");
  if (!Object.hasOwn(raw, "resumed")) return new Refusal("resumed", "required");
  const v_resumed = decodeCallFlag(raw["resumed"]);
  if (v_resumed instanceof Refusal) return v_resumed.at("resumed");
  return { available: v_available, revision: v_revision, applied: v_applied, ...(v_target === undefined ? {} : { target: v_target }), ...(v_machine === undefined ? {} : { machine: v_machine }), sources: v_sources, ...(v_operation === undefined ? {} : { operation: v_operation }), ...(v_destination === undefined ? {} : { destination: v_destination }), resumed: v_resumed };
}

export type T_LinkLevel = number & { readonly [brand]: "Service.LinkLevel" };

export function isLinkLevel(raw: unknown): raw is T_LinkLevel {
  return typeof raw === "number" && Number.isSafeInteger(raw) && raw >= 0 && raw <= 2;
}
export function makeLinkLevel(raw: unknown): T_LinkLevel | Refusal {
  return isLinkLevel(raw) ? raw : new Refusal("", "LinkLevel", raw);
}

export function decodeLinkLevel(raw: unknown): T_LinkLevel | Refusal {
  return makeLinkLevel(raw);
}

export type T_LinkBounds = { readonly min?: T_LinkLevel; readonly max?: T_LinkLevel };

export function decodeLinkBounds(raw: unknown): T_LinkBounds | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["min", "max"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  const v_min = Object.hasOwn(raw, "min") ? decodeLinkLevel(raw["min"]) : undefined;
  if (v_min instanceof Refusal) return v_min.at("min");
  const v_max = Object.hasOwn(raw, "max") ? decodeLinkLevel(raw["max"]) : undefined;
  if (v_max instanceof Refusal) return v_max.at("max");
  return { ...(v_min === undefined ? {} : { min: v_min }), ...(v_max === undefined ? {} : { max: v_max }) };
}

export type T_TranscriptLimit = number & { readonly [brand]: "Service.TranscriptLimit" };

export function isTranscriptLimit(raw: unknown): raw is T_TranscriptLimit {
  return typeof raw === "number" && Number.isSafeInteger(raw) && raw >= 1 && raw <= 128;
}
export function makeTranscriptLimit(raw: unknown): T_TranscriptLimit | Refusal {
  return isTranscriptLimit(raw) ? raw : new Refusal("", "TranscriptLimit", raw);
}

export function decodeTranscriptLimit(raw: unknown): T_TranscriptLimit | Refusal {
  return makeTranscriptLimit(raw);
}

export type T_LinkTimeout = number & { readonly [brand]: "Service.LinkTimeout" };

export function isLinkTimeout(raw: unknown): raw is T_LinkTimeout {
  return typeof raw === "number" && Number.isSafeInteger(raw) && raw >= 1000 && raw <= 60000;
}
export function makeLinkTimeout(raw: unknown): T_LinkTimeout | Refusal {
  return isLinkTimeout(raw) ? raw : new Refusal("", "LinkTimeout", raw);
}

export function decodeLinkTimeout(raw: unknown): T_LinkTimeout | Refusal {
  return makeLinkTimeout(raw);
}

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
