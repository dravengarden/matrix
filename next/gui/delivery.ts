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
    case "unclear":
    case undefined: return unknown();
  }
}

export async function delivery(
  service: Service, row: T_Summary | undefined, path: string,
  id: string | undefined, req: Request, posted: Set<string>,
  receipts?: Pick<Storage, "getItem" | "setItem">,
  shared = false,
): Promise<Response> {
  if (row === undefined) return new Response(null, { status: 404 });
  if (path === "delivery" && id !== undefined && id !== "") return receipt(service, row.session, id);
  const target = row.steer?.target;
  const hold = row.holds?.[0] ?? row.issue?.reason ?? null;
  if (path === "delivery-policy") {
    if (!shared || req.method !== "PUT") return new Response(null, {status: 404});
    const saved = await service.deliveryPolicy(row.session, await req.json().catch(() => null));
    return saved instanceof Response ? saved : Response.json(saved);
  }
  if (path === "delivery-options") {
    const saved = shared ? await service.deliveryPolicy(row.session) : undefined;
    if (saved instanceof Response) return saved;
    return Response.json({
      target: target ?? row.wrap ?? null, wrap_up_steering: Boolean(row.wrap), steer: Boolean(target), controls: { version: 1, next_checkpoint: row.steer?.checkpoint === true },
      status: status(row), paused: row.paused === true, hold,
      policy: saved ?? { mode: "next_turn", revision: 0 },
    });
  }
  const body: unknown = await req.json().catch(() => undefined);
  const reject = () => Response.json({ status: "not_delivered" });
  if (!record(body) || typeof body["operation"] !== "string" || body["operation"] === "") return reject();
  const { text, operation, content } = body;
  const key = "matrix.steer." + JSON.stringify([row.session, operation]);
  try {
    const storage = receipts ?? (typeof window === "undefined" ? undefined : window.localStorage);
    // Check before checking the current turn. A replay can arrive after it ended.
    if (posted.has(key) || storage?.getItem(key) === "1") return receipt(service, row.session, operation);
    if (hold !== null || typeof text !== "string" || text.trim() === "" || text.trimStart().startsWith("/") ||
        body["consume_source"] !== undefined || !array(content) || content.length > 1 ||
        content.some((part) => !record(part) || part["type"] !== "text" || part["text"] !== text))
      return reject();
    if (row.steer === undefined || target === undefined || !record(body["target"]) ||
        target.worker_epoch !== body["target"]["worker_epoch"] ||
        target.turn_id !== body["target"]["turn_id"]) return unavailable();
    if (body["delivery"] !== "current_turn" &&
        !(body["delivery"] === "next_checkpoint" && row.steer.checkpoint === true)) return reject();
    storage?.setItem(key, "1");
    posted.add(key);
  } catch {
    return unknown();
  }
  const checkpoint = body["delivery"] === "next_checkpoint";
  const answer = await service.command({
    tag: "steer", ...(checkpoint ? { checkpoint } : {}), session: row.session, prompt: row.steer.prompt, target, operation, text,
  });
  if (answer.tag === "refused") return Response.json({ status: "not_delivered" });
  return answer.tag === "ok" && answer.response.tag === "accepted" &&
    answer.response.operation === operation && answer.response.session === row.session
    ? Response.json({ status: "pending" }) : unknown();
}
