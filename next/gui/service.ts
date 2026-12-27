// Calls to the new service. A change is sent once per call and never repeated here.
import { decodeCommandAnswer, Refusal as ContractRefusal } from "../contract/contract.generated.ts";
import { strictJson } from "../contract/strict-json.ts";
import {
  decodeTranscriptAsk,
  decodeNotice,
  decodeTranscript,
  decodeRequest,
  decodeResponse,
  Refusal,
  type T_Response,
  type T_Summary,
} from "../crates/service/contract.generated.ts";
import type { Page } from "./wire.ts";

export type Call = (path: string, init: RequestInit) => Promise<Response>;
export type Answer =
  | { readonly tag: "ok"; readonly response: T_Response }
  | { readonly tag: "refused"; readonly reason: string }
  | { readonly tag: "signed_out" }
  /** No evidence either way. The caller keeps the text and shows it as unconfirmed. */
  | { readonly tag: "unknown" };

const post = (body: unknown): RequestInit => ({
  method: "POST",
  signal: AbortSignal.timeout(15000),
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
      const rawReply = strictJson(await reply.text(), 8_388_608, 64);
      const body = decodeResponse(rawReply);
      if (body instanceof Refusal) {
        const answer = decodeCommandAnswer(rawReply);
        if (
          !(answer instanceof ContractRefusal) &&
          answer.tag === "not_accepted" &&
          (reply.ok || reply.status === 409 || reply.status === 422)
        )
          return { tag: "refused", reason: answer.reason };
        return { tag: "unknown" };
      }
      if (body.tag !== "error")
        return reply.ok ? { tag: "ok", response: body } : { tag: "unknown" };
      return (reply.status === 409 || reply.status === 422) &&
        body.rule.startsWith("not accepted: ")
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
    const ask = decodeTranscriptAsk({ session, limit: 128, ...range });
    if (
      ask instanceof Refusal ||
      !newSession(session) ||
      (ask.after !== undefined && ask.before !== undefined)
    )
      throw new Error("Invalid transcript request.");
    const reply = await this.#call("/v1/transcript", post(ask));
    if (!reply.ok) throw new Error(`transcript ${String(reply.status)}`);
    const page = decodeTranscript(strictJson(await reply.text(), 2 ** 27, 8));
    if (
      page instanceof Refusal ||
      page.events.length > 128 ||
      page.first > page.last ||
      (page.first === 0) !== (page.last === 0)
    )
      throw new Error("Invalid transcript bounds.");
    let next = range.after === undefined ? page.events[0]?.position : range.after + 1;
    for (const row of page.events) {
      if (
        row.position >= (range.before ?? Infinity) ||
        row.position !== next ||
        row.position < page.first ||
        row.position === 0 ||
        row.position > page.last
      )
        throw new Error("Invalid transcript position.");
      next = row.position + 1;
    }
    const end = Math.min(page.last, (range.before ?? Infinity) - 1);
    if (
      range.after === undefined
        ? end >= page.first && end > 0 && next !== end + 1
        : range.after < page.last && page.events.length === 0
    )
      throw new Error("Incomplete transcript page.");
    return page;
  }

  async *watch(signal: AbortSignal): AsyncGenerator<string | null> {
    const reply = await this.#call("/v1/watch", { ...post({}), signal });
    if (!reply.ok || reply.body === null) throw new Error(`watch ${String(reply.status)}`);
    const reader = reply.body.getReader();
    const decoder = new TextDecoder("utf-8", { fatal: true });
    let rest = "";
    try {
      for (;;) {
        const { done, value } = await reader.read();
        if (done) return;
        const lines = (rest + decoder.decode(value, { stream: true })).split("\n");
        rest = lines.pop() ?? "";
        if (rest.length > 4096) throw new Error("Watch notice too large.");
        for (const line of lines) {
          const row = decodeNotice(strictJson(line, 4096, 3));
          if (row instanceof Refusal || (row.session !== undefined && !newSession(row.session)))
            throw new Error("Invalid notice.");
          yield row.session ?? null;
        }
      }
    } finally {
      await reader.cancel();
    }
  }
}

export function newSession(id: string): boolean {
  return id.startsWith("n-") && id.length > 2;
}

// A session can be continued under another call ID. Keep the observed
// parent/call pairs, never infer the destination from text or a worker ID.
export class CallChildren {
  readonly #children = new Map<string, Map<string, string>>();
  observe(row: T_Summary): boolean {
    const { parent, call, session } = row;
    if (
      parent === undefined ||
      call === undefined ||
      !newSession(parent) ||
      !newSession(session) ||
      parent === session
    )
      return false;
    let children = this.#children.get(parent);
    if (children === undefined) {
      children = new Map();
      this.#children.set(parent, children);
    }
    children.set(call.id, session);
    return true;
  }

  link(parent: string, call: string): string | undefined {
    const child = this.#children.get(parent)?.get(call);
    if (
      child === undefined ||
      !/^n-[a-zA-Z0-9_-]{1,126}$/.test(child) ||
      typeof location === "undefined" ||
      location.protocol !== "https:"
    )
      return undefined;
    const url = new URL("/", location.origin);
    url.searchParams.set("session", child);
    return url.href;
  }
}
