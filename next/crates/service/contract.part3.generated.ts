// Generated from contract.tsp. Do not edit.
export * from "./contract.part2.generated.ts";
import { Refusal, record, refusal, newer, type T_SaveDraftTag, decodeSaveDraftTag, type T_Id, decodeId, type T_PromptText, decodePromptText, type T_Attachments, decodeAttachments, type T_DraftMark, decodeDraftMark, type T_Count, decodeCount, type T_Detail, decodeDetail, type T_CallFlag, decodeCallFlag, type T_UploadDigest, decodeUploadDigest, type T_AutoPolicy, decodeAutoPolicy, brand, array, type T_Body, decodeBody, type T_AgentRef, decodeAgentRef, type T_StoppedQueue, decodeStoppedQueue } from "./contract.part2.generated.ts";


export type T_SaveDraft = { readonly tag: T_SaveDraftTag; readonly operation: T_Id; readonly session: T_Id; readonly text: T_PromptText; readonly content?: T_Attachments; readonly draft?: T_DraftMark };

export function decodeSaveDraft(raw: unknown): T_SaveDraft | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "session", "text", "content", "draft"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeSaveDraftTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "text")) return new Refusal("text", "required");
  const v_text = decodePromptText(raw["text"]);
  if (v_text instanceof Refusal) return v_text.at("text");
  const v_content = Object.hasOwn(raw, "content") ? decodeAttachments(raw["content"]) : undefined;
  if (v_content instanceof Refusal) return v_content.at("content");
  const v_draft = Object.hasOwn(raw, "draft") ? decodeDraftMark(raw["draft"]) : undefined;
  if (v_draft instanceof Refusal) return v_draft.at("draft");
  return { tag: v_tag, operation: v_operation, session: v_session, text: v_text, ...(v_content === undefined ? {} : { content: v_content }), ...(v_draft === undefined ? {} : { draft: v_draft }) };
}

export type T_DropDraftTag = "drop_draft";

export function decodeDropDraftTag(raw: unknown): T_DropDraftTag | Refusal {
  return raw === "drop_draft" ? raw : refusal;
}

export type T_DropDraft = { readonly tag: T_DropDraftTag; readonly operation: T_Id; readonly session: T_Id; readonly draft: T_DraftMark };

export function decodeDropDraft(raw: unknown): T_DropDraft | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "session", "draft"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeDropDraftTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "draft")) return new Refusal("draft", "required");
  const v_draft = decodeDraftMark(raw["draft"]);
  if (v_draft instanceof Refusal) return v_draft.at("draft");
  return { tag: v_tag, operation: v_operation, session: v_session, draft: v_draft };
}

export type T_DraftsTag = "drafts";

export function decodeDraftsTag(raw: unknown): T_DraftsTag | Refusal {
  return raw === "drafts" ? raw : refusal;
}

export type T_PageCursor = { readonly position: T_Count };

export function decodePageCursor(raw: unknown): T_PageCursor | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["position"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "position")) return new Refusal("position", "required");
  const v_position = decodeCount(raw["position"]);
  if (v_position instanceof Refusal) return v_position.at("position");
  return { position: v_position };
}

export type T_Drafts = { readonly tag: T_DraftsTag; readonly session: T_Id; readonly after?: T_PageCursor; readonly expected?: T_Count };

export function decodeDrafts(raw: unknown): T_Drafts | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "session", "after", "expected"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeDraftsTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  const v_after = Object.hasOwn(raw, "after") ? decodePageCursor(raw["after"]) : undefined;
  if (v_after instanceof Refusal) return v_after.at("after");
  const v_expected = Object.hasOwn(raw, "expected") ? decodeCount(raw["expected"]) : undefined;
  if (v_expected instanceof Refusal) return v_expected.at("expected");
  return { tag: v_tag, session: v_session, ...(v_after === undefined ? {} : { after: v_after }), ...(v_expected === undefined ? {} : { expected: v_expected }) };
}

export type T_SendNowTag = "send_now";

export function decodeSendNowTag(raw: unknown): T_SendNowTag | Refusal {
  return raw === "send_now" ? raw : refusal;
}

export type T_DeliveryTarget = { readonly worker_epoch: T_Detail; readonly turn_id: T_Detail };

export function decodeDeliveryTarget(raw: unknown): T_DeliveryTarget | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["worker_epoch", "turn_id"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "worker_epoch")) return new Refusal("worker_epoch", "required");
  const v_worker_epoch = decodeDetail(raw["worker_epoch"]);
  if (v_worker_epoch instanceof Refusal) return v_worker_epoch.at("worker_epoch");
  if (!Object.hasOwn(raw, "turn_id")) return new Refusal("turn_id", "required");
  const v_turn_id = decodeDetail(raw["turn_id"]);
  if (v_turn_id instanceof Refusal) return v_turn_id.at("turn_id");
  return { worker_epoch: v_worker_epoch, turn_id: v_turn_id };
}

export type T_SendNow = { readonly tag: T_SendNowTag; readonly operation: T_Id; readonly session: T_Id; readonly prompt: T_Id; readonly wrap?: T_DeliveryTarget };

export function decodeSendNow(raw: unknown): T_SendNow | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "session", "prompt", "wrap"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeSendNowTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "prompt")) return new Refusal("prompt", "required");
  const v_prompt = decodeId(raw["prompt"]);
  if (v_prompt instanceof Refusal) return v_prompt.at("prompt");
  const v_wrap = Object.hasOwn(raw, "wrap") ? decodeDeliveryTarget(raw["wrap"]) : undefined;
  if (v_wrap instanceof Refusal) return v_wrap.at("wrap");
  return { tag: v_tag, operation: v_operation, session: v_session, prompt: v_prompt, ...(v_wrap === undefined ? {} : { wrap: v_wrap }) };
}

export type T_PauseTag = "pause";

export function decodePauseTag(raw: unknown): T_PauseTag | Refusal {
  return raw === "pause" ? raw : refusal;
}

export type T_Pause = { readonly tag: T_PauseTag; readonly operation: T_Id; readonly session: T_Id; readonly paused: T_CallFlag; readonly pause_mark?: T_UploadDigest };

export function decodePause(raw: unknown): T_Pause | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "session", "paused", "pause_mark"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodePauseTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "paused")) return new Refusal("paused", "required");
  const v_paused = decodeCallFlag(raw["paused"]);
  if (v_paused instanceof Refusal) return v_paused.at("paused");
  const v_pause_mark = Object.hasOwn(raw, "pause_mark") ? decodeUploadDigest(raw["pause_mark"]) : undefined;
  if (v_pause_mark instanceof Refusal) return v_pause_mark.at("pause_mark");
  return { tag: v_tag, operation: v_operation, session: v_session, paused: v_paused, ...(v_pause_mark === undefined ? {} : { pause_mark: v_pause_mark }) };
}

export type T_MuteTag = "mute";

export function decodeMuteTag(raw: unknown): T_MuteTag | Refusal {
  return raw === "mute" ? raw : refusal;
}

export type T_Mute = { readonly tag: T_MuteTag; readonly operation: T_Id; readonly session: T_Id; readonly muted: T_CallFlag };

export function decodeMute(raw: unknown): T_Mute | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "session", "muted"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeMuteTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "muted")) return new Refusal("muted", "required");
  const v_muted = decodeCallFlag(raw["muted"]);
  if (v_muted instanceof Refusal) return v_muted.at("muted");
  return { tag: v_tag, operation: v_operation, session: v_session, muted: v_muted };
}

export type T_HibernateTag = "hibernate";

export function decodeHibernateTag(raw: unknown): T_HibernateTag | Refusal {
  return raw === "hibernate" ? raw : refusal;
}

export type T_UpdateWish = { readonly source: T_Detail; readonly target: T_Detail; readonly epoch: T_Count; readonly when_idle?: T_CallFlag };

export function decodeUpdateWish(raw: unknown): T_UpdateWish | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["source", "target", "epoch", "when_idle"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "source")) return new Refusal("source", "required");
  const v_source = decodeDetail(raw["source"]);
  if (v_source instanceof Refusal) return v_source.at("source");
  if (!Object.hasOwn(raw, "target")) return new Refusal("target", "required");
  const v_target = decodeDetail(raw["target"]);
  if (v_target instanceof Refusal) return v_target.at("target");
  if (!Object.hasOwn(raw, "epoch")) return new Refusal("epoch", "required");
  const v_epoch = decodeCount(raw["epoch"]);
  if (v_epoch instanceof Refusal) return v_epoch.at("epoch");
  const v_when_idle = Object.hasOwn(raw, "when_idle") ? decodeCallFlag(raw["when_idle"]) : undefined;
  if (v_when_idle instanceof Refusal) return v_when_idle.at("when_idle");
  return { source: v_source, target: v_target, epoch: v_epoch, ...(v_when_idle === undefined ? {} : { when_idle: v_when_idle }) };
}

export type T_Hibernate = { readonly tag: T_HibernateTag; readonly automatic?: T_AutoPolicy; readonly update?: T_UpdateWish; readonly reload?: T_CallFlag; readonly operation: T_Id; readonly session: T_Id };

export function decodeHibernate(raw: unknown): T_Hibernate | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "automatic", "update", "reload", "operation", "session"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeHibernateTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  const v_automatic = Object.hasOwn(raw, "automatic") ? decodeAutoPolicy(raw["automatic"]) : undefined;
  if (v_automatic instanceof Refusal) return v_automatic.at("automatic");
  const v_update = Object.hasOwn(raw, "update") ? decodeUpdateWish(raw["update"]) : undefined;
  if (v_update instanceof Refusal) return v_update.at("update");
  const v_reload = Object.hasOwn(raw, "reload") ? decodeCallFlag(raw["reload"]) : undefined;
  if (v_reload instanceof Refusal) return v_reload.at("reload");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  return { tag: v_tag, ...(v_automatic === undefined ? {} : { automatic: v_automatic }), ...(v_update === undefined ? {} : { update: v_update }), ...(v_reload === undefined ? {} : { reload: v_reload }), operation: v_operation, session: v_session };
}

export type T_InfoTag = "info";

export function decodeInfoTag(raw: unknown): T_InfoTag | Refusal {
  return raw === "info" ? raw : refusal;
}

export type T_Info = { readonly tag: T_InfoTag; readonly session: T_Id };

export function decodeInfo(raw: unknown): T_Info | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "session"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeInfoTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  return { tag: v_tag, session: v_session };
}

export type T_TrashTag = "trash";

export function decodeTrashTag(raw: unknown): T_TrashTag | Refusal {
  return raw === "trash" ? raw : refusal;
}

export type T_Trash = { readonly tag: T_TrashTag; readonly operation: T_Id; readonly session: T_Id; readonly children?: T_CallFlag };

export function decodeTrash(raw: unknown): T_Trash | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "session", "children"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeTrashTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  const v_children = Object.hasOwn(raw, "children") ? decodeCallFlag(raw["children"]) : undefined;
  if (v_children instanceof Refusal) return v_children.at("children");
  return { tag: v_tag, operation: v_operation, session: v_session, ...(v_children === undefined ? {} : { children: v_children }) };
}

export type T_RestoreTag = "restore";

export function decodeRestoreTag(raw: unknown): T_RestoreTag | Refusal {
  return raw === "restore" ? raw : refusal;
}

export type T_Restore = { readonly tag: T_RestoreTag; readonly operation: T_Id; readonly session: T_Id; readonly version?: T_Count };

export function decodeRestore(raw: unknown): T_Restore | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "session", "version"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeRestoreTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  const v_version = Object.hasOwn(raw, "version") ? decodeCount(raw["version"]) : undefined;
  if (v_version instanceof Refusal) return v_version.at("version");
  return { tag: v_tag, operation: v_operation, session: v_session, ...(v_version === undefined ? {} : { version: v_version }) };
}

export type T_RestoreShownTag = "restore_shown";

export function decodeRestoreShownTag(raw: unknown): T_RestoreShownTag | Refusal {
  return raw === "restore_shown" ? raw : refusal;
}

export type T_RestoreShown = { readonly tag: T_RestoreShownTag; readonly operation: T_Id; readonly session: T_Id };

export function decodeRestoreShown(raw: unknown): T_RestoreShown | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "session"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeRestoreShownTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  return { tag: v_tag, operation: v_operation, session: v_session };
}

export type T_RenameTag = "rename";

export function decodeRenameTag(raw: unknown): T_RenameTag | Refusal {
  return raw === "rename" ? raw : refusal;
}

export type T_Title = string & { readonly [brand]: "Service.Title" };

export function isTitle(raw: unknown): raw is T_Title {
  return typeof raw === "string" && raw.isWellFormed() && /[^\p{White_Space}]/u.test(raw) && Array.from(raw).length <= 160;
}
export function makeTitle(raw: unknown): T_Title | Refusal {
  return isTitle(raw) ? raw : new Refusal("", "Title", raw);
}

export function decodeTitle(raw: unknown): T_Title | Refusal {
  return makeTitle(raw);
}

export type T_Rename = { readonly tag: T_RenameTag; readonly operation: T_Id; readonly session: T_Id; readonly title: T_Title };

export function decodeRename(raw: unknown): T_Rename | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "session", "title"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeRenameTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "title")) return new Refusal("title", "required");
  const v_title = decodeTitle(raw["title"]);
  if (v_title instanceof Refusal) return v_title.at("title");
  return { tag: v_tag, operation: v_operation, session: v_session, title: v_title };
}

export type T_SetOptionTag = "set_option";

export function decodeSetOptionTag(raw: unknown): T_SetOptionTag | Refusal {
  return raw === "set_option" ? raw : refusal;
}

export type T_OptionValue = null | boolean | number | string | readonly T_OptionValue[] | { readonly [key: string]: T_OptionValue };

export function decodeOptionValue(raw: unknown): T_OptionValue | Refusal {
  let remaining = 512;
  function valid(value: unknown, depth: number): value is T_OptionValue {
    if (depth > 32 || --remaining < 0) return false;
    if (value === null || typeof value === "boolean") return true;
    if (typeof value === "number") return Math.abs(value) <= Number.MAX_SAFE_INTEGER;
    if (typeof value === "string") {
      remaining -= value.length;
      return remaining >= 0 && value.isWellFormed();
    }
    if (array(value)) {
      for (const v of value) if (!valid(v, depth + 1)) return false;
      return true;
    }
    if (!record(value)) return false;
    for (const key of Object.keys(value)) {
      remaining -= key.length;
      if (!key.isWellFormed() || !valid(value[key], depth + 1)) return false;
    }
    return true;
  }
  return valid(raw, 0) && new TextEncoder().encode(JSON.stringify(raw)).length <= 512 ? raw : refusal;
}

export type T_SetOption = { readonly tag: T_SetOptionTag; readonly operation: T_Id; readonly session: T_Id; readonly option: T_Id; readonly value: T_OptionValue };

export function decodeSetOption(raw: unknown): T_SetOption | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "session", "option", "value"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeSetOptionTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "option")) return new Refusal("option", "required");
  const v_option = decodeId(raw["option"]);
  if (v_option instanceof Refusal) return v_option.at("option");
  if (!Object.hasOwn(raw, "value")) return new Refusal("value", "required");
  const v_value = decodeOptionValue(raw["value"]);
  if (v_value instanceof Refusal) return v_value.at("value");
  return { tag: v_tag, operation: v_operation, session: v_session, option: v_option, value: v_value };
}

export type T_SteerTag = "steer";

export function decodeSteerTag(raw: unknown): T_SteerTag | Refusal {
  return raw === "steer" ? raw : refusal;
}

export type T_SourceKind = "queued" | "draft";

export function decodeSourceKind(raw: unknown): T_SourceKind | Refusal {
  return raw === "queued" || raw === "draft" ? raw : new Refusal("", "queued | draft", raw);
}

export type T_SteerSource = { readonly kind: T_SourceKind; readonly id: T_Id; readonly revision?: T_Count };

export function decodeSteerSource(raw: unknown): T_SteerSource | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["kind", "id", "revision"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "kind")) return new Refusal("kind", "required");
  const v_kind = decodeSourceKind(raw["kind"]);
  if (v_kind instanceof Refusal) return v_kind.at("kind");
  if (!Object.hasOwn(raw, "id")) return new Refusal("id", "required");
  const v_id = decodeId(raw["id"]);
  if (v_id instanceof Refusal) return v_id.at("id");
  const v_revision = Object.hasOwn(raw, "revision") ? decodeCount(raw["revision"]) : undefined;
  if (v_revision instanceof Refusal) return v_revision.at("revision");
  return { kind: v_kind, id: v_id, ...(v_revision === undefined ? {} : { revision: v_revision }) };
}

export type T_Steer = { readonly tag: T_SteerTag; readonly consume_source?: T_SteerSource; readonly operation: T_Id; readonly session: T_Id; readonly prompt: T_Id; readonly text: T_Body; readonly checkpoint?: T_CallFlag; readonly target?: T_DeliveryTarget };

export function decodeSteer(raw: unknown): T_Steer | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "consume_source", "operation", "session", "prompt", "text", "checkpoint", "target"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeSteerTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  const v_consume_source = Object.hasOwn(raw, "consume_source") ? decodeSteerSource(raw["consume_source"]) : undefined;
  if (v_consume_source instanceof Refusal) return v_consume_source.at("consume_source");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "prompt")) return new Refusal("prompt", "required");
  const v_prompt = decodeId(raw["prompt"]);
  if (v_prompt instanceof Refusal) return v_prompt.at("prompt");
  if (!Object.hasOwn(raw, "text")) return new Refusal("text", "required");
  const v_text = decodeBody(raw["text"]);
  if (v_text instanceof Refusal) return v_text.at("text");
  const v_checkpoint = Object.hasOwn(raw, "checkpoint") ? decodeCallFlag(raw["checkpoint"]) : undefined;
  if (v_checkpoint instanceof Refusal) return v_checkpoint.at("checkpoint");
  const v_target = Object.hasOwn(raw, "target") ? decodeDeliveryTarget(raw["target"]) : undefined;
  if (v_target instanceof Refusal) return v_target.at("target");
  return { tag: v_tag, ...(v_consume_source === undefined ? {} : { consume_source: v_consume_source }), operation: v_operation, session: v_session, prompt: v_prompt, text: v_text, ...(v_checkpoint === undefined ? {} : { checkpoint: v_checkpoint }), ...(v_target === undefined ? {} : { target: v_target }) };
}

export type T_EndAnywayTag = "end_anyway";

export function decodeEndAnywayTag(raw: unknown): T_EndAnywayTag | Refusal {
  return raw === "end_anyway" ? raw : refusal;
}

export type T_EndAnyway = { readonly tag: T_EndAnywayTag; readonly operation: T_Id; readonly session: T_Id; readonly end_id: T_Id };

export function decodeEndAnyway(raw: unknown): T_EndAnyway | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "session", "end_id"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeEndAnywayTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "end_id")) return new Refusal("end_id", "required");
  const v_end_id = decodeId(raw["end_id"]);
  if (v_end_id instanceof Refusal) return v_end_id.at("end_id");
  return { tag: v_tag, operation: v_operation, session: v_session, end_id: v_end_id };
}

export type T_EndWorkerTag = "end_worker";

export function decodeEndWorkerTag(raw: unknown): T_EndWorkerTag | Refusal {
  return raw === "end_worker" ? raw : refusal;
}

export type T_EndWorker = { readonly tag: T_EndWorkerTag; readonly operation: T_Id; readonly session: T_Id; readonly attempt_id: T_Id };

export function decodeEndWorker(raw: unknown): T_EndWorker | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "session", "attempt_id"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeEndWorkerTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "attempt_id")) return new Refusal("attempt_id", "required");
  const v_attempt_id = decodeId(raw["attempt_id"]);
  if (v_attempt_id instanceof Refusal) return v_attempt_id.at("attempt_id");
  return { tag: v_tag, operation: v_operation, session: v_session, attempt_id: v_attempt_id };
}

export type T_DismissTag = "dismiss";

export function decodeDismissTag(raw: unknown): T_DismissTag | Refusal {
  return raw === "dismiss" ? raw : refusal;
}

export type T_Dismiss = { readonly tag: T_DismissTag; readonly operation: T_Id; readonly session: T_Id; readonly input_id: T_Detail };

export function decodeDismiss(raw: unknown): T_Dismiss | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "session", "input_id"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeDismissTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "input_id")) return new Refusal("input_id", "required");
  const v_input_id = decodeDetail(raw["input_id"]);
  if (v_input_id instanceof Refusal) return v_input_id.at("input_id");
  return { tag: v_tag, operation: v_operation, session: v_session, input_id: v_input_id };
}

export type T_ReevaluateTag = "reevaluate";

export function decodeReevaluateTag(raw: unknown): T_ReevaluateTag | Refusal {
  return raw === "reevaluate" ? raw : refusal;
}

export type T_Reevaluate = { readonly tag: T_ReevaluateTag; readonly operation: T_Id; readonly session: T_Id; readonly input_id: T_Detail };

export function decodeReevaluate(raw: unknown): T_Reevaluate | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "session", "input_id"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeReevaluateTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "input_id")) return new Refusal("input_id", "required");
  const v_input_id = decodeDetail(raw["input_id"]);
  if (v_input_id instanceof Refusal) return v_input_id.at("input_id");
  return { tag: v_tag, operation: v_operation, session: v_session, input_id: v_input_id };
}

export type T_ReplyTag = "reply";

export function decodeReplyTag(raw: unknown): T_ReplyTag | Refusal {
  return raw === "reply" ? raw : refusal;
}

export type T_ReadReply = { readonly tag: T_ReplyTag; readonly session: T_Id; readonly reference: T_Detail; readonly offset: T_Count };

export function decodeReadReply(raw: unknown): T_ReadReply | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "session", "reference", "offset"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeReplyTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "reference")) return new Refusal("reference", "required");
  const v_reference = decodeDetail(raw["reference"]);
  if (v_reference instanceof Refusal) return v_reference.at("reference");
  if (!Object.hasOwn(raw, "offset")) return new Refusal("offset", "required");
  const v_offset = decodeCount(raw["offset"]);
  if (v_offset instanceof Refusal) return v_offset.at("offset");
  return { tag: v_tag, session: v_session, reference: v_reference, offset: v_offset };
}

export type T_ResumeTag = "resume";

export function decodeResumeTag(raw: unknown): T_ResumeTag | Refusal {
  return raw === "resume" ? raw : refusal;
}

export type T_Resume = { readonly tag: T_ResumeTag; readonly operation: T_Id; readonly session: T_Id; readonly pause_mark?: T_UploadDigest };

export function decodeResume(raw: unknown): T_Resume | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "session", "pause_mark"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeResumeTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  const v_pause_mark = Object.hasOwn(raw, "pause_mark") ? decodeUploadDigest(raw["pause_mark"]) : undefined;
  if (v_pause_mark instanceof Refusal) return v_pause_mark.at("pause_mark");
  return { tag: v_tag, operation: v_operation, session: v_session, ...(v_pause_mark === undefined ? {} : { pause_mark: v_pause_mark }) };
}

export type T_CreateTag = "create";

export function decodeCreateTag(raw: unknown): T_CreateTag | Refusal {
  return raw === "create" ? raw : refusal;
}

export type T_LinkedSources = readonly T_Id[];

export function decodeLinkedSources(raw: unknown): T_LinkedSources | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 32) return new Refusal("", "length <= 32", raw.length);
  const values = new Array<T_Id>();
  for (const item of raw) {
    const value = decodeId(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_Create = { readonly tag: T_CreateTag; readonly title?: T_Title; readonly agent?: T_AgentRef; readonly sources?: T_LinkedSources; readonly operation: T_Id; readonly session: T_Id; readonly provider: T_Id; readonly project?: T_Id; readonly first?: T_PromptText; readonly model?: T_Detail; readonly effort?: T_Detail; readonly mode?: T_Id };

export function decodeCreate(raw: unknown): T_Create | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "title", "agent", "sources", "operation", "session", "provider", "project", "first", "model", "effort", "mode"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodeCreateTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  const v_title = Object.hasOwn(raw, "title") ? decodeTitle(raw["title"]) : undefined;
  if (v_title instanceof Refusal) return v_title.at("title");
  const v_agent = Object.hasOwn(raw, "agent") ? decodeAgentRef(raw["agent"]) : undefined;
  if (v_agent instanceof Refusal) return v_agent.at("agent");
  const v_sources = Object.hasOwn(raw, "sources") ? decodeLinkedSources(raw["sources"]) : undefined;
  if (v_sources instanceof Refusal) return v_sources.at("sources");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "provider")) return new Refusal("provider", "required");
  const v_provider = decodeId(raw["provider"]);
  if (v_provider instanceof Refusal) return v_provider.at("provider");
  const v_project = Object.hasOwn(raw, "project") ? decodeId(raw["project"]) : undefined;
  if (v_project instanceof Refusal) return v_project.at("project");
  const v_first = Object.hasOwn(raw, "first") ? decodePromptText(raw["first"]) : undefined;
  if (v_first instanceof Refusal) return v_first.at("first");
  const v_model = Object.hasOwn(raw, "model") ? decodeDetail(raw["model"]) : undefined;
  if (v_model instanceof Refusal) return v_model.at("model");
  const v_effort = Object.hasOwn(raw, "effort") ? decodeDetail(raw["effort"]) : undefined;
  if (v_effort instanceof Refusal) return v_effort.at("effort");
  const v_mode = Object.hasOwn(raw, "mode") ? decodeId(raw["mode"]) : undefined;
  if (v_mode instanceof Refusal) return v_mode.at("mode");
  return { tag: v_tag, ...(v_title === undefined ? {} : { title: v_title }), ...(v_agent === undefined ? {} : { agent: v_agent }), ...(v_sources === undefined ? {} : { sources: v_sources }), operation: v_operation, session: v_session, provider: v_provider, ...(v_project === undefined ? {} : { project: v_project }), ...(v_first === undefined ? {} : { first: v_first }), ...(v_model === undefined ? {} : { model: v_model }), ...(v_effort === undefined ? {} : { effort: v_effort }), ...(v_mode === undefined ? {} : { mode: v_mode }) };
}

export type T_PromptTag = "prompt";

export function decodePromptTag(raw: unknown): T_PromptTag | Refusal {
  return raw === "prompt" ? raw : refusal;
}

export type T_QueueAction = "send_all" | "drop";

export function decodeQueueAction(raw: unknown): T_QueueAction | Refusal {
  return raw === "send_all" || raw === "drop" ? raw : new Refusal("", "send_all | drop", raw);
}

export type T_QueueChoice = { readonly action: T_QueueAction; readonly prompts: T_StoppedQueue };

export function decodeQueueChoice(raw: unknown): T_QueueChoice | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["action", "prompts"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "action")) return new Refusal("action", "required");
  const v_action = decodeQueueAction(raw["action"]);
  if (v_action instanceof Refusal) return v_action.at("action");
  if (!Object.hasOwn(raw, "prompts")) return new Refusal("prompts", "required");
  const v_prompts = decodeStoppedQueue(raw["prompts"]);
  if (v_prompts instanceof Refusal) return v_prompts.at("prompts");
  return { action: v_action, prompts: v_prompts };
}

export type T_OwnHolds = readonly T_Id[];

export function decodeOwnHolds(raw: unknown): T_OwnHolds | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 8) return new Refusal("", "length <= 8", raw.length);
  const values = new Array<T_Id>();
  for (const item of raw) {
    const value = decodeId(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_Prompt = { readonly tag: T_PromptTag; readonly operation: T_Id; readonly session: T_Id; readonly text: T_PromptText; readonly content?: T_Attachments; readonly after_stop?: T_QueueChoice; readonly front?: T_CallFlag; readonly wrap?: T_DeliveryTarget; readonly draft?: T_DraftMark; readonly held?: T_CallFlag; readonly pause_mark?: T_UploadDigest; readonly own_holds?: T_OwnHolds };

export function decodePrompt(raw: unknown): T_Prompt | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "operation", "session", "text", "content", "after_stop", "front", "wrap", "draft", "held", "pause_mark", "own_holds"];
  if (!newer) for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "tag")) return new Refusal("tag", "required");
  const v_tag = decodePromptTag(raw["tag"]);
  if (v_tag instanceof Refusal) return v_tag.at("tag");
  if (!Object.hasOwn(raw, "operation")) return new Refusal("operation", "required");
  const v_operation = decodeId(raw["operation"]);
  if (v_operation instanceof Refusal) return v_operation.at("operation");
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "text")) return new Refusal("text", "required");
  const v_text = decodePromptText(raw["text"]);
  if (v_text instanceof Refusal) return v_text.at("text");
  const v_content = Object.hasOwn(raw, "content") ? decodeAttachments(raw["content"]) : undefined;
  if (v_content instanceof Refusal) return v_content.at("content");
  const v_after_stop = Object.hasOwn(raw, "after_stop") ? decodeQueueChoice(raw["after_stop"]) : undefined;
  if (v_after_stop instanceof Refusal) return v_after_stop.at("after_stop");
  const v_front = Object.hasOwn(raw, "front") ? decodeCallFlag(raw["front"]) : undefined;
  if (v_front instanceof Refusal) return v_front.at("front");
  const v_wrap = Object.hasOwn(raw, "wrap") ? decodeDeliveryTarget(raw["wrap"]) : undefined;
  if (v_wrap instanceof Refusal) return v_wrap.at("wrap");
  const v_draft = Object.hasOwn(raw, "draft") ? decodeDraftMark(raw["draft"]) : undefined;
  if (v_draft instanceof Refusal) return v_draft.at("draft");
  const v_held = Object.hasOwn(raw, "held") ? decodeCallFlag(raw["held"]) : undefined;
  if (v_held instanceof Refusal) return v_held.at("held");
  const v_pause_mark = Object.hasOwn(raw, "pause_mark") ? decodeUploadDigest(raw["pause_mark"]) : undefined;
  if (v_pause_mark instanceof Refusal) return v_pause_mark.at("pause_mark");
  const v_own_holds = Object.hasOwn(raw, "own_holds") ? decodeOwnHolds(raw["own_holds"]) : undefined;
  if (v_own_holds instanceof Refusal) return v_own_holds.at("own_holds");
  return { tag: v_tag, operation: v_operation, session: v_session, text: v_text, ...(v_content === undefined ? {} : { content: v_content }), ...(v_after_stop === undefined ? {} : { after_stop: v_after_stop }), ...(v_front === undefined ? {} : { front: v_front }), ...(v_wrap === undefined ? {} : { wrap: v_wrap }), ...(v_draft === undefined ? {} : { draft: v_draft }), ...(v_held === undefined ? {} : { held: v_held }), ...(v_pause_mark === undefined ? {} : { pause_mark: v_pause_mark }), ...(v_own_holds === undefined ? {} : { own_holds: v_own_holds }) };
}
