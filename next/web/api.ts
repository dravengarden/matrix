import {
  request as decodeRequest,
  reply as decodeResponse,
  type Page as T_RecordPage,
  type Request as T_Request,
  type Reply as T_Response,
} from "./preview.ts";
import {
  Refusal,
  type T_Approval,
} from "../crates/service/contract.generated.ts";
import { strictJson } from "../contract/strict-json.ts";

function same(page: T_RecordPage, session: string): boolean {
  return (
    page.summary.session === session &&
    new Set(page.items.map((i) => i.prompt)).size === page.items.length
  );
}

function matches(q: T_Request, r: T_Response): boolean {
  switch (r.tag) {
    case "error":
      return r.rule.trim() !== "" && r.field.trim() !== "";
    case "listing":
      return (
        q.tag === "list" &&
        new Set(r.sessions.map((s) => s.session)).size === r.sessions.length
      );
    case "record":
      return (q.tag === "history" || q.tag === "reasons") && same(r, q.session);
    case "lookup_result":
      return (
        q.tag === "lookup" &&
        q.operation === r.operation &&
        same(r.record, q.session)
      );
    case "accepted":
      if (
        q.tag === "list" ||
        q.tag === "lookup" ||
        q.tag === "history" ||
        q.tag === "reasons" ||
        q.session !== r.session ||
        q.operation !== r.operation
      )
        return false;
      return q.tag === "create"
        ? r.start !== undefined &&
            (r.start.tag !== "unknown" || r.start.attempt_id === q.operation)
        : r.start === undefined;
  }
}

export class Refused extends Error {}
export async function command(
  raw: unknown,
  send: (url: string, options: RequestInit) => Promise<Response> = fetch,
): Promise<T_Response> {
  const request = decodeRequest(raw);
  if (request instanceof Refusal)
    throw new Refused(
      "Check " +
        (request.field === "" ? "the fields" : request.field) +
        ". Use a valid ID and up to 8,192 characters per prompt.",
    );
  const response = await send("/v1/commands", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(request),
    redirect: "error",
    cache: "no-store",
    signal: AbortSignal.timeout(8000),
  });
  const value = decodeResponse(
    strictJson(await response.text(), 4 * 1024 * 1024, 24),
  );
  if (!matches(request, value)) throw new Error("Unexpected service reply");
  if (
    value.tag === "error" &&
    [400, 401, 403, 409, 422].includes(response.status)
  )
    throw new Refused(value.field + " · " + value.rule);
  if (!response.ok || value.tag === "error")
    throw new Error("No confirmed response");
  return value;
}

export function approval(
  reason: T_Approval,
  option: string,
): {
  readonly tag: "approve";
  readonly epoch: number;
  readonly sequence: number;
  readonly request: string;
  readonly option: string;
} {
  const { epoch, sequence, request } = reason;
  return { tag: "approve", epoch, sequence, request, option };
}
