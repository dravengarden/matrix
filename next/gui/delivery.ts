import { isNotice } from "./notices.ts";
import { isTruthy } from "./truth.ts";
// Legacy delivery endpoints. A POST accepts an instruction. Only the
// worker's receipt can say it was injected into the target turn.
import { array, record, type T_Draft, type T_Editing, type T_RecordPage, type T_SteerSource, type T_Summary } from "../crates/service/contract.generated.ts";
import { status } from "./actions.ts";
import type { Service } from "./service.ts";

const unknown = () => Response.json({ status: "unknown" });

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

interface Saved {
  readonly history: T_RecordPage | undefined;
  readonly drafts: readonly T_Draft[];
}

function sourceOf(saved: Saved | undefined, raw: unknown, text: unknown): T_SteerSource | undefined {
  if (saved == null || !record(raw) || typeof raw["id"] !== "string") return;
  const id = raw["id"];
  if (raw["kind"] === "queued") {
    const row = saved.history?.items.find((item) => item.prompt === id);
    if (row != null && row.text === text && !isNotice(row) && !isTruthy(row.content?.length) && saved.history?.queue?.prompts.includes(row.prompt) === true)
      return { kind: "queued", id: row.prompt };
  }
  if (raw["kind"] === "draft") {
    const row = saved.drafts.find((item) => item.id === id);
    if (row != null && row.text === text && !isTruthy(row.content?.length))
      return { kind: "draft", id: row.id, revision: row.revision };
  }
  return;
}

export async function delivery(
  service: Service, row: T_Summary | undefined, path: string,
  id: string | undefined, req: Request, posted: Set<string>,
  receipts?: Pick<Storage, "getItem" | "setItem">,
  saved?: Saved, editing?: T_Editing,
  shared = false, canSubmit?: (session: string) => boolean, refused?: Set<string>,
  waiting = false,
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
      target: target ?? row.wrap ?? null, wrap_up_steering: Boolean(row.wrap), steer: Boolean(target), ...(waiting ? { wrap_up_queued_supported: true, wrap_up_draft_supported: true } : {}), controls: { version: 1, next_checkpoint: row.steer?.checkpoint === true },
      editing: isTruthy(editing), editing_id: editing?.id ?? null, editing_token: editing?.token ?? null,
      status: status(row), paused: row.paused === true, hold,
      policy: saved ?? { mode: "next_turn", revision: 0 },
    });
  }
  const body: unknown = await req.json().catch(() => undefined);
  const reject = () => {
    if (record(body) && typeof body["operation"] === "string" && body["operation"] !== "")
      refused?.add(body["operation"]);
    return Response.json({ status: "not_delivered" });
  };
  if (!record(body) || typeof body["operation"] !== "string" || body["operation"] === "") return reject();
  const { text, operation, content } = body;
  const consume = sourceOf(saved, body["consume_source"], text);
  const key = "matrix.steer." + JSON.stringify([row.session, operation]);
  try {
    const storage = receipts ?? (typeof window === "undefined" ? undefined : window.localStorage);
    // Check before checking the current turn. A replay can arrive after it ended.
    if (posted.has(key) || storage?.getItem(key) === "1") return receipt(service, row.session, operation);
    if (canSubmit?.(row.session) === false || hold !== null || typeof text !== "string" || text.trim() === "" || text.trimStart().startsWith("/") ||
        (body["consume_source"] !== undefined && consume == null) || !array(content) || content.length > 1 ||
        content.some((part) => !record(part) || part["type"] !== "text" || part["text"] !== text))
      return reject();
    // The old page interprets turn_unavailable as permission to enqueue.
    // A stale Steer must stay a visible non-delivery for the person to resolve.
    if (row.steer === undefined || target === undefined || !record(body["target"]) ||
        target.worker_epoch !== body["target"]["worker_epoch"] ||
        target.turn_id !== body["target"]["turn_id"]) return reject();
    if (body["delivery"] !== "current_turn" &&
        !(body["delivery"] === "next_checkpoint" && row.steer.checkpoint === true)) return reject();
    refused?.delete(operation);
    storage?.setItem(key, "1");
    posted.add(key);
  } catch {
    return unknown();
  }
  const checkpoint = body["delivery"] === "next_checkpoint";
  const answer = await service.command({
    tag: "steer", ...(consume != null ? { consume_source: consume } : {}), ...(checkpoint ? { checkpoint } : {}), session: row.session, prompt: row.steer.prompt, target, operation, text,
  });
  if (answer.tag === "refused") return reject();
  return answer.tag === "ok" && answer.response.tag === "accepted" &&
    answer.response.operation === operation && answer.response.session === row.session
    ? Response.json({ status: "pending" }) : unknown();
}
