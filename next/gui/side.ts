import {
  decodeSideAsk,
  decodeSideRead,
  decodeSideReply,
  fromService,
  Refusal,
  type T_SideReply,
} from "../crates/service/contract.generated.ts";
import type { Call } from "./service.ts";

export function side(call: Call, supports: (session: string) => boolean) {
  async function post(path: string, body: unknown): Promise<Response> {
    if (body instanceof Refusal) throw new Error("Invalid question");
    return call(path, {
      method: "POST",
      headers: { "content-type": "application/json" },
      signal: AbortSignal.timeout(15000),
      body: JSON.stringify(body),
    });
  }
  return {
    async read(session: string, operation?: string): Promise<T_SideReply> {
      // The global offer enables polling even while viewing another provider.
      // A prior operation still needs its authoritative receipt.
      if (!operation && !supports(session)) throw new Error("No side question provider");
      const response = await post(
        "/v1/side/read",
        decodeSideRead({ session, ...(operation ? { operation } : {}) }),
      );
      if (!response.ok) throw new Error("No live worker");
      const raw: unknown = await response.json();
      const answer = fromService(() => decodeSideReply(raw));
      if (answer instanceof Refusal) throw new Error("Invalid side answer");
      return answer;
    },
    async ask(input: unknown): Promise<boolean> {
      const response = await post("/v1/side", decodeSideAsk(input));
      if (response.status === 202) return true;
      if (response.status === 409 || response.status === 403) return false;
      throw new Error("Question unconfirmed");
    },
  };
}

import { array } from "../crates/service/contract.generated.ts";
import type { Json } from "./wire.ts";

const uncertain = "The outcome is unknown. The question will not be sent again.";
const unavailable = "Question unavailable. Check the live worker and side question limit.";

export class SideQuestions {
  readonly #api: ReturnType<typeof side>;
  readonly #workers = new Map<string, string>();
  readonly #checking = new Map<string, number>();
  readonly #again = new Map<string, ReturnType<typeof setTimeout>>();
  readonly #pending = new Map<string, { operation: string; interrupt: () => void }>();
  #generation = 0;
  #enabled = false;
  #supports: (session: string) => boolean = () => false;
  readonly #interval: number;
  constructor(call: Call, interval = 10000) {
    this.#interval = interval;
    this.#api = side(call, (session) => this.#supports(session));
  }
  reset(enabled: boolean, supports: (session: string) => boolean = () => false): void {
    this.#supports = supports;
    ++this.#generation;
    for (const request of this.#pending.values()) request.interrupt();
    this.#enabled = enabled;
    this.#workers.clear();
    this.#checking.clear();
    for (const timer of this.#again.values()) clearTimeout(timer);
    this.#again.clear();
    this.#pending.clear();
  }
  metadata(session: string): Json {
    return this.#enabled ? { btw: this.capabilities(session) } : {};
  }
  capabilities(session: string): Json {
    return { supported: this.#workers.has(session), streaming: false, cancel: false, multi_turn: false, promote_native: false };
  }
  // Probe only opened conversations. Optional worker reads never delay the transcript.
  async probe(session: string, changed: () => void): Promise<void> {
    if (!this.#enabled) return;
    const due = this.#checking.get(session) ?? 0;
    const delay = due - Date.now();
    // Worker attachment can follow the initial transcript and be the last
    // change on a quiet session. Coalesce changes without missing that edge.
    if (delay > 0) {
      if (!this.#again.has(session)) {
        this.#again.set(session, setTimeout(() => {
          this.#again.delete(session);
          void this.probe(session, changed);
        }, Number.isFinite(delay) ? delay : this.#interval));
      }
      return;
    }
    clearTimeout(this.#again.get(session));
    this.#again.delete(session);
    const generation = this.#generation;
    this.#checking.set(session, Infinity);
    const result = await this.#api.read(session).catch(() => undefined);
    if (generation !== this.#generation) return;
    this.#checking.set(session, Date.now() + this.#interval);
    const before = this.#workers.get(session);
    if (result?.worker) this.#workers.set(session, result.worker);
    else this.#workers.delete(session);
    if (before !== result?.worker) changed();
  }
  discard(session: string, conversation: unknown): void {
    if (typeof conversation === "string") this.#pending.delete(JSON.stringify([session, conversation]));
  }
  async ask(session: string, message: Json, send: (event: Json) => void): Promise<void> {
    const { request_id: operation, conversation_id: conversation, question, history } = message;
    const worker = this.#workers.get(session);
    const emit = (event: Json) => send({ type: "btw_event", session_id: session, conversation_id: conversation, request_id: operation, event });
    const fail = (message: string) => emit({ kind: "error", message });
    if (!worker || typeof operation !== "string" || typeof conversation !== "string" ||
        typeof question !== "string" || !question.trim() || question.length > 2048 ||
        (history !== undefined && (!array(history) || history.length !== 0))) return fail(unavailable);
    const key = JSON.stringify([session, conversation]);
    if (this.#pending.get(key)?.operation === operation) return;
    if (this.#pending.has(key) || this.#pending.size >= 32) return fail(unavailable);
    const request = { operation, interrupt: () => fail(uncertain) };
    this.#pending.set(key, request);
    const current = () => this.#pending.get(key) === request;
    try {
      // A lost submission response permits only a read of the same operation.
      const accepted = await this.#api.ask({ session, operation, worker, question }).catch(() => undefined);
      if (!current()) return;
      if (accepted === false) return fail(unavailable);
      for (let i = 0; i < 120 && current(); i++) {
        const reply = await this.#api.read(session, operation);
        if (!current()) return;
        if (reply.operation !== operation || reply.question !== question) return fail(uncertain);
        if (reply.state === "answered" && reply.answer !== undefined)
          return emit({ kind: "completed", answer: reply.answer, synthetic: false });
        if (reply.state !== "pending") return fail(reply.state === "refused" ? unavailable : uncertain);
        await new Promise((resolve) => setTimeout(resolve, 1000));
      }
      if (current()) fail(uncertain);
    } catch {
      if (current()) fail(uncertain);
    } finally {
      if (current()) this.#pending.delete(key);
    }
  }
}
