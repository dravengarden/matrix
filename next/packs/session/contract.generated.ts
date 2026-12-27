// Generated from contract.tsp. Do not edit.
export * from "./contract.part1.generated.ts";
import { Refusal, record, refusal, type T_Key, decodeKey, type T_Count, decodeCount, type T_Provider, decodeProvider, type T_Echo, decodeEcho, type T_Finished, decodeFinished, type T_Question, decodeQuestion, type T_Exit, decodeExit, type T_Submission, decodeSubmission } from "./contract.part1.generated.ts";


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
