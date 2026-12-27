// Generated from contract.tsp. Do not edit.
export * from "./contract.part1.generated.ts";
import { Refusal, record, refusal, type T_Key, decodeKey, type T_Count, decodeCount, type T_Echo, decodeEcho, type T_Finished, decodeFinished, type T_Question, decodeQuestion, type T_Exit, decodeExit, type T_Submission, decodeSubmission } from "./contract.part1.generated.ts";


export type T_StopPayload = { readonly session: T_Key; readonly epoch: T_Count; readonly attempt_id: T_Key; readonly running: T_Key };

export function decodeStopPayload(raw: unknown): T_StopPayload | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "epoch", "attempt_id", "running"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "session")) return refusal;
  const v_session = decodeKey(raw["session"]);
  if (v_session instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "epoch")) return refusal;
  const v_epoch = decodeCount(raw["epoch"]);
  if (v_epoch instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "attempt_id")) return refusal;
  const v_attempt_id = decodeKey(raw["attempt_id"]);
  if (v_attempt_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "running")) return refusal;
  const v_running = decodeKey(raw["running"]);
  if (v_running instanceof Refusal) return refusal;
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
    default: return refusal;
  }
}

export type T_WritePayload = { readonly session: T_Key; readonly epoch: T_Count; readonly attempt_id: T_Key; readonly prompt: T_Submission };

export function decodeWritePayload(raw: unknown): T_WritePayload | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "epoch", "attempt_id", "prompt"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "session")) return refusal;
  const v_session = decodeKey(raw["session"]);
  if (v_session instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "epoch")) return refusal;
  const v_epoch = decodeCount(raw["epoch"]);
  if (v_epoch instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "attempt_id")) return refusal;
  const v_attempt_id = decodeKey(raw["attempt_id"]);
  if (v_attempt_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "prompt")) return refusal;
  const v_prompt = decodeSubmission(raw["prompt"]);
  if (v_prompt instanceof Refusal) return refusal;
  return { session: v_session, epoch: v_epoch, attempt_id: v_attempt_id, prompt: v_prompt };
}
