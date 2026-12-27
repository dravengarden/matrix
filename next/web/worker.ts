// Temporary boundary until the joined service's command and worker view
// reach the generated contract here. Never derive a worker from a prompt ID.
import {
  array,
  decodeId,
  decodeRequest,
  decodeResponse,
  record,
  Refusal,
  type T_Request,
  type T_Response,
  type T_RecordPage,
  type T_Id,
} from "../crates/service/contract.generated.ts";

type End = {
  readonly tag: "end_worker";
  readonly session: T_Id;
  readonly operation: T_Id;
  readonly attempt_id: T_Id;
};
export type Request = T_Request | End;
export function requestOf(raw: unknown): Request | Refusal {
  if (record(raw) && raw["tag"] === "end_worker") {
    const session = decodeId(raw["session"]),
      operation = decodeId(raw["operation"]),
      attempt_id = decodeId(raw["attempt_id"]);
    if (
      !(
        session instanceof Refusal ||
        operation instanceof Refusal ||
        attempt_id instanceof Refusal
      ) &&
      Object.keys(raw).length === 4
    )
      return { tag: "end_worker", session, operation, attempt_id };
  }
  return decodeRequest(raw);
}
export interface WorkerView {
  readonly attempt_id: string;
  readonly state: "available" | "ending" | "ended" | "unknown";
  readonly reason?: string;
}
export type History = T_RecordPage & { readonly worker?: WorkerView };
export type Reply = Exclude<T_Response, { tag: "record" }> | History;

function withoutWorker(summary: unknown): unknown {
  if (!record(summary)) return summary;
  const fields = { ...summary };
  delete fields["worker"];
  return fields;
}
export function responseOf(raw: unknown): Reply | Refusal {
  if (!record(raw)) return decodeResponse(raw);
  if (raw["tag"] === "listing" && array(raw["sessions"]))
    return decodeResponse({
      ...raw,
      sessions: raw["sessions"].map(withoutWorker),
    });
  if (
    raw["tag"] === "lookup_result" &&
    record(raw["record"]) &&
    record(raw["record"]["summary"])
  )
    return decodeResponse({
      ...raw,
      record: {
        ...raw["record"],
        summary: withoutWorker(raw["record"]["summary"]),
      },
    });
  if (
    raw["tag"] !== "record" ||
    !record(raw["summary"]) ||
    !Object.hasOwn(raw["summary"], "worker")
  )
    return decodeResponse(raw);
  const { worker, ...summary } = raw["summary"];
  const page = decodeResponse({ ...raw, summary });
  if (page instanceof Refusal || page.tag !== "record" || !record(worker))
    return page;
  const attempt_id = decodeId(worker["attempt_id"]),
    state = worker["state"],
    reason = worker["reason"];
  if (
    attempt_id instanceof Refusal ||
    (state !== "available" &&
      state !== "ending" &&
      state !== "ended" &&
      state !== "unknown") ||
    (reason !== undefined && typeof reason !== "string")
  )
    return page;
  return {
    ...page,
    worker: { attempt_id, state, ...(reason === undefined ? {} : { reason }) },
  };
}
