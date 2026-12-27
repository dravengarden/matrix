// Only the optional worker status is pending in the generated history.
// Never infer an End target from a prompt ID.
import {
  array,
  decodeId,
  decodeResponse,
  record,
  Refusal,
  type T_Response,
  type T_RecordPage,
} from "../crates/service/contract.generated.ts";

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
