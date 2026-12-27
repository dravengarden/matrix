// Calls to the new service. A change is sent once per call and never repeated here.
import { strictJson } from "../contract/strict-json.ts";
import {
  array,
  decodeRequest,
  decodeResponse,
  record,
  Refusal,
  type T_Response,
} from "../crates/service/contract.generated.ts";
import type { Frame, Page } from "./wire.ts";

export type Call = (path: string, init: RequestInit) => Promise<Response>;
export type Answer =
  | { readonly tag: "ok"; readonly response: T_Response }
  | { readonly tag: "refused"; readonly reason: string }
  | { readonly tag: "signed_out" }
  /** No evidence either way. The caller keeps the text and shows it as unconfirmed. */
  | { readonly tag: "unknown" };

const post = (body: unknown): RequestInit => ({
  method: "POST",
  headers: { "content-type": "application/json" },
  credentials: "same-origin",
  cache: "no-store",
  redirect: "error",
  body: JSON.stringify(body),
});

export class Service {
  readonly #call: Call;
  constructor(call: Call) {
    this.#call = call;
  }

  async command(raw: unknown): Promise<Answer> {
    const request = decodeRequest(raw);
    if (request instanceof Refusal)
      return { tag: "refused", reason: `${request.field}: ${request.rule}` };
    try {
      const reply = await this.#call("/v1/commands", post(request));
      if (reply.status === 401) return { tag: "signed_out" };
      const body = decodeResponse(strictJson(await reply.text(), 8_388_608, 64));
      if (body instanceof Refusal) return { tag: "unknown" };
      if (body.tag !== "error")
        return reply.ok ? { tag: "ok", response: body } : { tag: "unknown" };
      return reply.status === 409 || reply.status === 422
        ? { tag: "refused", reason: body.rule }
        : { tag: "unknown" };
    } catch {
      return { tag: "unknown" };
    }
  }

  /** Newest frames without a range, older ones before a position, new ones after it. */
  async transcript(
    session: string,
    range: { readonly after?: number; readonly before?: number },
  ): Promise<Page> {
    const reply = await this.#call("/v1/transcript", post({ session, limit: 128, ...range }));
    if (!reply.ok) throw new Error(`transcript ${String(reply.status)}`);
    return page(await reply.json());
  }

  /** Says only that something is new. A lost line costs nothing, positions are read again. */
  async *watch(signal: AbortSignal): AsyncGenerator<string | null> {
    const reply = await this.#call("/v1/watch", { signal, cache: "no-store" });
    if (!reply.ok || reply.body === null) throw new Error(`watch ${String(reply.status)}`);
    const reader = reply.body.getReader();
    const decoder = new TextDecoder();
    let rest = "";
    for (;;) {
      const { done, value } = await reader.read();
      if (done) return;
      const lines = (rest + decoder.decode(value, { stream: true })).split("\n");
      rest = lines.pop() ?? "";
      for (const line of lines) {
        const row: unknown = JSON.parse(line);
        yield record(row) && typeof row["session"] === "string" ? row["session"] : null;
      }
    }
  }
}

const whole = (raw: unknown): raw is number =>
  typeof raw === "number" && Number.isSafeInteger(raw) && raw >= 0;
function page(raw: unknown): Page {
  if (!record(raw) || !array(raw["events"]) || !whole(raw["first"]) || !whole(raw["last"]))
    throw new Error("transcript page: invalid type");
  const events = raw["events"].map((row): Frame => {
    if (!record(row) || !whole(row["position"]) || typeof row["frame"] !== "string")
      throw new Error("transcript event: invalid type");
    const { position, frame, prompt } = { prompt: undefined, ...row, position: row["position"], frame: row["frame"] };
    return { position, frame, ...(typeof prompt === "string" ? { prompt } : {}) };
  });
  return { events, first: raw["first"], last: raw["last"] };
}
