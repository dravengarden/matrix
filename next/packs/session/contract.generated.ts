// Generated from contract.tsp. Do not edit.
export * from "./contract.part1.generated.ts";
import { Refusal, array, type T_Receipt, decodeReceipt, record, refusal, type T_Key, decodeKey, type T_Items, decodeItems, type T_Body, decodeBody, type T_Count, decodeCount, type T_Provider, decodeProvider, type T_Echo, decodeEcho, type T_Finished, decodeFinished, type T_Question, decodeQuestion, type T_Exit, decodeExit, type T_Submission, decodeSubmission } from "./contract.part1.generated.ts";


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

export type T_History = { readonly session: T_Key; readonly original_session: T_Key; readonly start_id?: T_Key; readonly items: T_Items; readonly attempts: T_Receipts };

export function decodeHistory(raw: unknown): T_History | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "original_session", "start_id", "items", "attempts"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeKey(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  if (!Object.hasOwn(raw, "original_session")) return new Refusal("original_session", "required");
  const v_original_session = decodeKey(raw["original_session"]);
  if (v_original_session instanceof Refusal) return v_original_session.at("original_session");
  const v_start_id = Object.hasOwn(raw, "start_id") ? decodeKey(raw["start_id"]) : undefined;
  if (v_start_id instanceof Refusal) return v_start_id.at("start_id");
  if (!Object.hasOwn(raw, "items")) return new Refusal("items", "required");
  const v_items = decodeItems(raw["items"]);
  if (v_items instanceof Refusal) return v_items.at("items");
  if (!Object.hasOwn(raw, "attempts")) return new Refusal("attempts", "required");
  const v_attempts = decodeReceipts(raw["attempts"]);
  if (v_attempts instanceof Refusal) return v_attempts.at("attempts");
  return { session: v_session, original_session: v_original_session, ...(v_start_id === undefined ? {} : { start_id: v_start_id }), items: v_items, attempts: v_attempts };
}

export type T_NotifyPayload = { readonly session: T_Key; readonly target: T_Key; readonly prompt: T_Key; readonly text: T_Body };

export function decodeNotifyPayload(raw: unknown): T_NotifyPayload | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "target", "prompt", "text"];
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
  if (!Object.hasOwn(raw, "text")) return new Refusal("text", "required");
  const v_text = decodeBody(raw["text"]);
  if (v_text instanceof Refusal) return v_text.at("text");
  return { session: v_session, target: v_target, prompt: v_prompt, text: v_text };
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

export type T_WritePayload = { readonly session: T_Key; readonly epoch: T_Count; readonly attempt_id: T_Key; readonly prompt: T_Submission };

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
  const v_prompt = decodeSubmission(raw["prompt"]);
  if (v_prompt instanceof Refusal) return v_prompt.at("prompt");
  return { session: v_session, epoch: v_epoch, attempt_id: v_attempt_id, prompt: v_prompt };
}
