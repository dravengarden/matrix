// Generated from contract.tsp. Do not edit.
export * from "./contract.part1.generated.ts";
import { Refusal, record, refusal, type T_Key, decodeKey, type T_Status, decodeStatus, array, type T_ReplyRef, decodeReplyRef, type T_StartView, decodeStartView, type T_Items, decodeItems, type T_Count, decodeCount, type T_Provider, decodeProvider, type T_Echo, decodeEcho, type T_Finished, decodeFinished, type T_Question, decodeQuestion, type T_Exit, decodeExit } from "./contract.part1.generated.ts";


export type T_Receipt = { readonly attempt_id: T_Key; readonly status: T_Status };

export function decodeReceipt(raw: unknown): T_Receipt | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["attempt_id", "status"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "attempt_id")) return new Refusal("attempt_id", "required");
  const v_attempt_id = decodeKey(raw["attempt_id"]);
  if (v_attempt_id instanceof Refusal) return v_attempt_id.at("attempt_id");
  if (!Object.hasOwn(raw, "status")) return new Refusal("status", "required");
  const v_status = decodeStatus(raw["status"]);
  if (v_status instanceof Refusal) return v_status.at("status");
  return { attempt_id: v_attempt_id, status: v_status };
}

export type T_Receipts = readonly T_Receipt[];

export function decodeReceipts(raw: unknown): T_Receipts | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 512) return new Refusal("", "length <= 512", raw.length);
  const values = new Array<T_Receipt>();
  for (const item of raw) {
    const value = decodeReceipt(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_Notice = { readonly id: T_Key; readonly target: T_Key; readonly prompt: T_Key; readonly reply?: T_ReplyRef };

export function decodeNotice(raw: unknown): T_Notice | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["id", "target", "prompt", "reply"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "id")) return new Refusal("id", "required");
  const v_id = decodeKey(raw["id"]);
  if (v_id instanceof Refusal) return v_id.at("id");
  if (!Object.hasOwn(raw, "target")) return new Refusal("target", "required");
  const v_target = decodeKey(raw["target"]);
  if (v_target instanceof Refusal) return v_target.at("target");
  if (!Object.hasOwn(raw, "prompt")) return new Refusal("prompt", "required");
  const v_prompt = decodeKey(raw["prompt"]);
  if (v_prompt instanceof Refusal) return v_prompt.at("prompt");
  const v_reply = Object.hasOwn(raw, "reply") ? decodeReplyRef(raw["reply"]) : undefined;
  if (v_reply instanceof Refusal) return v_reply.at("reply");
  return { id: v_id, target: v_target, prompt: v_prompt, ...(v_reply === undefined ? {} : { reply: v_reply }) };
}

export type T_Notices = readonly T_Notice[];

export function decodeNotices(raw: unknown): T_Notices | Refusal {
  if (!array(raw)) return new Refusal("", "array", raw);
  if (raw.length > 128) return new Refusal("", "length <= 128", raw.length);
  const values = new Array<T_Notice>();
  for (const item of raw) {
    const value = decodeNotice(item);
    if (value instanceof Refusal) return value.at(String(values.length));
    values.push(value);
  }
  return values;
}

export type T_History = { readonly session: T_Key; readonly start: T_StartView; readonly items: T_Items; readonly attempts: T_Receipts; readonly notices: T_Notices };

export function decodeHistory(raw: unknown): T_History | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "start", "items", "attempts", "notices"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeKey(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "start")) return new Refusal("start", "required");
  const v_start = decodeStartView(raw["start"]);
  if (v_start instanceof Refusal) return v_start.at("start");
  if (!Object.hasOwn(raw, "items")) return new Refusal("items", "required");
  const v_items = decodeItems(raw["items"]);
  if (v_items instanceof Refusal) return v_items.at("items");
  if (!Object.hasOwn(raw, "attempts")) return new Refusal("attempts", "required");
  const v_attempts = decodeReceipts(raw["attempts"]);
  if (v_attempts instanceof Refusal) return v_attempts.at("attempts");
  if (!Object.hasOwn(raw, "notices")) return new Refusal("notices", "required");
  const v_notices = decodeNotices(raw["notices"]);
  if (v_notices instanceof Refusal) return v_notices.at("notices");
  return { session: v_session, start: v_start, items: v_items, attempts: v_attempts, notices: v_notices };
}

export type T_NotifyPayload = { readonly session: T_Key; readonly target: T_Key; readonly prompt: T_Key; readonly reply?: T_ReplyRef };

export function decodeNotifyPayload(raw: unknown): T_NotifyPayload | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "target", "prompt", "reply"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeKey(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "target")) return new Refusal("target", "required");
  const v_target = decodeKey(raw["target"]);
  if (v_target instanceof Refusal) return v_target.at("target");
  if (!Object.hasOwn(raw, "prompt")) return new Refusal("prompt", "required");
  const v_prompt = decodeKey(raw["prompt"]);
  if (v_prompt instanceof Refusal) return v_prompt.at("prompt");
  const v_reply = Object.hasOwn(raw, "reply") ? decodeReplyRef(raw["reply"]) : undefined;
  if (v_reply instanceof Refusal) return v_reply.at("reply");
  return { session: v_session, target: v_target, prompt: v_prompt, ...(v_reply === undefined ? {} : { reply: v_reply }) };
}

export type T_PromptRef = { readonly prompt: T_Key; readonly text_id: T_Key };

export function decodePromptRef(raw: unknown): T_PromptRef | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["prompt", "text_id"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "prompt")) return new Refusal("prompt", "required");
  const v_prompt = decodeKey(raw["prompt"]);
  if (v_prompt instanceof Refusal) return v_prompt.at("prompt");
  if (!Object.hasOwn(raw, "text_id")) return new Refusal("text_id", "required");
  const v_text_id = decodeKey(raw["text_id"]);
  if (v_text_id instanceof Refusal) return v_text_id.at("text_id");
  return { prompt: v_prompt, text_id: v_text_id };
}

export type T_StartPayload = { readonly session: T_Key; readonly epoch: T_Count; readonly attempt_id: T_Key; readonly provider: T_Provider };

export function decodeStartPayload(raw: unknown): T_StartPayload | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "epoch", "attempt_id", "provider"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeKey(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "epoch")) return new Refusal("epoch", "required");
  const v_epoch = decodeCount(raw["epoch"]);
  if (v_epoch instanceof Refusal) return v_epoch.at("epoch");
  if (!Object.hasOwn(raw, "attempt_id")) return new Refusal("attempt_id", "required");
  const v_attempt_id = decodeKey(raw["attempt_id"]);
  if (v_attempt_id instanceof Refusal) return v_attempt_id.at("attempt_id");
  if (!Object.hasOwn(raw, "provider")) return new Refusal("provider", "required");
  const v_provider = decodeProvider(raw["provider"]);
  if (v_provider instanceof Refusal) return v_provider.at("provider");
  return { session: v_session, epoch: v_epoch, attempt_id: v_attempt_id, provider: v_provider };
}

export type T_StopPayload = { readonly session: T_Key; readonly epoch: T_Count; readonly attempt_id: T_Key; readonly running: T_Key };

export function decodeStopPayload(raw: unknown): T_StopPayload | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "epoch", "attempt_id", "running"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeKey(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "epoch")) return new Refusal("epoch", "required");
  const v_epoch = decodeCount(raw["epoch"]);
  if (v_epoch instanceof Refusal) return v_epoch.at("epoch");
  if (!Object.hasOwn(raw, "attempt_id")) return new Refusal("attempt_id", "required");
  const v_attempt_id = decodeKey(raw["attempt_id"]);
  if (v_attempt_id instanceof Refusal) return v_attempt_id.at("attempt_id");
  if (!Object.hasOwn(raw, "running")) return new Refusal("running", "required");
  const v_running = decodeKey(raw["running"]);
  if (v_running instanceof Refusal) return v_running.at("running");
  return { session: v_session, epoch: v_epoch, attempt_id: v_attempt_id, running: v_running };
}

export type T_Worker = T_Echo | T_Finished | T_Question | T_Exit;

export function decodeWorker(raw: unknown): T_Worker | Refusal {
  if (!record(raw) || !Object.hasOwn(raw, "tag")) return refusal;
  switch (raw["tag"]) {
    case "echo": return decodeEcho(raw);
    case "finished": return decodeFinished(raw);
    case "question": return decodeQuestion(raw);
    case "exit": return decodeExit(raw);
    default: return new Refusal("tag", "known variant", raw["tag"]);
  }
}

export type T_WritePayload = { readonly session: T_Key; readonly epoch: T_Count; readonly attempt_id: T_Key; readonly prompt: T_PromptRef };

export function decodeWritePayload(raw: unknown): T_WritePayload | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "epoch", "attempt_id", "prompt"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeKey(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "epoch")) return new Refusal("epoch", "required");
  const v_epoch = decodeCount(raw["epoch"]);
  if (v_epoch instanceof Refusal) return v_epoch.at("epoch");
  if (!Object.hasOwn(raw, "attempt_id")) return new Refusal("attempt_id", "required");
  const v_attempt_id = decodeKey(raw["attempt_id"]);
  if (v_attempt_id instanceof Refusal) return v_attempt_id.at("attempt_id");
  if (!Object.hasOwn(raw, "prompt")) return new Refusal("prompt", "required");
  const v_prompt = decodePromptRef(raw["prompt"]);
  if (v_prompt instanceof Refusal) return v_prompt.at("prompt");
  return { session: v_session, epoch: v_epoch, attempt_id: v_attempt_id, prompt: v_prompt };
}
