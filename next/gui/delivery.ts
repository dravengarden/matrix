// Legacy delivery endpoints. A POST accepts an instruction. Only the
// worker's receipt can say it was injected into the target turn.
import { array, record, type T_Summary } from "../crates/service/contract.generated.ts";
import { status } from "./actions.ts";
import type { Service } from "./service.ts";

const unknown = () => Response.json({ status: "unknown" });
const unavailable = () => Response.json({ status: "not_delivered", reason: "turn_unavailable" });

async function receipt(service: Service, session: string, operation: string): Promise<Response> {
  const answer = await service.command({ tag: "lookup", session, operation });
  if (answer.tag !== "ok") return unknown();
  const result = answer.response;
  if (result.tag !== "lookup_result" || result.operation !== operation ||
      result.record.summary.session !== session) return unknown();
  const addition = result.record.items.flatMap((item) => item.steers ?? [])
    .find((s) => s.operation === operation);
  switch (addition?.state) {
    case "taken": return Response.json({ status: "injected" });
    case "not_delivered": return Response.json({ status: "not_delivered" });
    case "waiting":
    case "sending": return Response.json({ status: "pending" });
    default: return unknown();
  }
}

export async function delivery(
  service: Service, row: T_Summary | undefined, path: string,
  id: string | undefined, req: Request,
): Promise<Response> {
  if (!row) return new Response(null, { status: 404 });
  if (path === "delivery" && id) return receipt(service, row.session, id);
  const target = row.steer?.target;
  const hold = row.holds?.[0] ?? row.issue?.reason ?? null;
  if (path === "delivery-options") {
    return Response.json({
      target: target ?? row.wrap ?? null, wrap_up_steering: Boolean(row.wrap), steer: Boolean(target), controls: { version: 1, next_checkpoint: row.steer?.checkpoint === true },
      status: status(row), paused: row.paused === true, hold,
      policy: { mode: "next_turn", revision: 0 },
    });
  }
  // A hold must not make the page fall back to a fresh next-turn prompt.
  if (hold) return Response.json({ status: "not_delivered" });
  const body: unknown = await req.json().catch(() => undefined);
  if (!row.steer || !target || !record(body) || !record(body["target"]) ||
      target.worker_epoch !== body["target"]["worker_epoch"] ||
      target.turn_id !== body["target"]["turn_id"]) return unavailable();
  const checkpoint = body["delivery"] === "next_checkpoint" && row.steer.checkpoint === true;
  const { text, operation, content } = body;
  if (typeof operation !== "string" || typeof text !== "string" ||
      (!checkpoint && body["delivery"] !== "current_turn") || body["consume_source"] !== undefined ||
      !array(content) || content.length > 1 ||
      content.some((part) => !record(part) || part["type"] !== "text" || part["text"] !== text))
    return Response.json({ status: "not_delivered" });
  const answer = await service.command({
    tag: "steer", ...(checkpoint ? { checkpoint } : {}), session: row.session, prompt: row.steer.prompt, target, operation, text,
  });
  if (answer.tag === "refused") return Response.json({ status: "not_delivered" });
  return answer.tag === "ok" && answer.response.tag === "accepted" &&
    answer.response.operation === operation && answer.response.session === row.session
    ? Response.json({ status: "pending" }) : unknown();
}
