// Never infer an End target from a prompt ID.
import {
  array,
  decodeWorkerView,
  type T_WorkerView,
  decodeResponse,
  record,
  Refusal,
  type T_Response,
  type T_RecordPage,
} from "../crates/service/contract.generated.ts";

export type WorkerView = T_WorkerView;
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
  const view = decodeWorkerView(worker);
  return view instanceof Refusal ? page : { ...page, worker: view };
}
