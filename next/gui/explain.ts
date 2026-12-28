import { decodeExplainAsk, decodeExplainPoint, record, Refusal } from "../crates/service/contract.generated.ts";
import { fork, type Copied } from "./fork.ts";
import type { Service } from "./service.ts";

/** The page submits its own question only after the fork has a receipt. */
export async function explain(service: Service, source: string, body: unknown): Promise<Copied> {
  const refused = (reason: string): Copied => ({ state: "refused", reason });
  if (!record(body) || body["latest_completed"] !== true ||
      typeof body["operation"] !== "string" ||
      Object.keys(body).some((key) => !["operation", "latest_completed", "reuse"].includes(key)))
    return refused("Invalid review fork. Nothing was sent.");
  const reuse = body["reuse"];
  const ask = decodeExplainAsk({ session: source, ...(reuse === undefined ? {} : { reuse }) });
  if (ask instanceof Refusal) return refused("Invalid review session. Nothing was sent.");
  const point = await service.read("/v1/repository/explain", ask, decodeExplainPoint);
  if (point.tag !== "ok") return refused("Cannot confirm a completed turn for this session. Nothing was sent.");
  if (point.value.reuse !== undefined) {
    if (point.value.reuse !== reuse || reuse === source)
      return refused("Cannot confirm the earlier fork. Nothing was sent.");
    return { state: "done", session: point.value.reuse };
  }
  return fork(service, source, {
    operation: body["operation"],
    ...(point.value.message === undefined ? {} : { message_id: point.value.message }),
  });
}
