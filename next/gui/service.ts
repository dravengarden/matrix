import { confirmedTakeBack } from "./dispatch.ts";
import { type Hold, type Observed, validMark, receipt } from "./holds.ts";

import { SideQuestions } from "./side.ts";
import { Children } from "./children.ts";
// Calls to the new service. A change is sent once per call and never repeated here.
import { decodeCommandAnswer, Refusal as ContractRefusal } from "../contract/contract.generated.ts";
import { strictJson } from "../contract/strict-json.ts";
import {
  decodeTranscriptAsk,
  decodeMoveDraft,
  decodeQueueLease,
  decodeDraftOrder,
  decodePolicyRequest,
  decodeDeliveryPolicy,
  decodeTimeDraft,
  decodeStored,
  decodeNotice,
  decodeTranscript,
  decodeFiles,
  decodeFilesAsk,
  decodeFolders,
  decodeRequest,
  decodeResponse,
  decodeTrashState,
  fromService,
  record,
  Refusal,
  type T_FolderAsk,
  type T_Folders,
  type T_DeliveryPolicy,
  type T_Response,
  type T_Summary,
  type T_TrashAsk,
} from "../crates/service/contract.generated.ts";
import type { Page } from "./wire.ts";

export type Call = (path: string, init: RequestInit) => Promise<Response>;
export type Answer =
  | { readonly tag: "ok"; readonly response: T_Response }
  | { readonly tag: "refused"; readonly reason: string; readonly takenBack?: true }
  | { readonly tag: "signed_out" }
  /** No evidence either way. The caller keeps the text and shows it as unconfirmed. */
  | { readonly tag: "unknown"; readonly canStopChecking?: boolean };

export function acknowledged(answer: Answer, tag: "accepted" | "stored", session: string, operation: unknown): boolean {
  return answer.tag === "ok" && answer.response.tag === tag &&
    answer.response.session === session && answer.response.operation === operation;
}

export type Read<T> =
  | { readonly tag: "ok"; readonly value: T }
  | { readonly tag: "refused"; readonly status: number; readonly reason: string };
export type Arranged =
  | { readonly tag: "ok"; readonly folders: T_Folders }
  | { readonly tag: "refused"; readonly reason: string }
  | { readonly tag: "unknown" };

export interface Found {
  readonly files: readonly string[];
  readonly notice?: string;
}

const IN_TRASH = "not accepted: this session is in Trash, restore it first";
/** What the old service says when a session in the Trash is written to. */
export const TRASHED = "This session is in Trash. Restore it to continue.";
const clear = (reason: string): string => (reason === IN_TRASH ? TRASHED : reason);

/** The newer fields of a row this page can read. The service leaves out the others. */
const READS = "files,commands,muted,paused,drafts,clear,tree,changes,repository,extensions,pulls,selection,calls,forked,answers,trash_kept,trash_family,login_scope,update,handoff,delivery,agent,automatic,memory_notice,queue_lease,policy_revision,context_time,pause_mark,call_notes";
const post = (body: unknown, patience: number | AbortSignal = 15000): RequestInit => ({
  method: "POST",
  signal: typeof patience === "number" ? AbortSignal.timeout(patience) : patience,
  headers: { "content-type": "application/json", "matrix-reads": READS },
  credentials: "same-origin",
  cache: "no-store",
  redirect: "error",
  body: JSON.stringify(body),
});

import { download, policy, type Link } from "./link.ts";
import { put, restore, Attachments } from "./uploads.ts";
import type { Shelved } from "./trash.ts";
export class Service {
  readonly children: Children;
  readonly questions: SideQuestions;
  #link: Link | undefined;
  readonly #cache: Attachments;
  progress?: () => void;

  configure(offers: unknown): void {
    this.#link = policy(offers);
  }

  get adaptive(): boolean {
    return this.#link !== undefined;
  }
  upload(session: string, item: Parameters<typeof put>[1], refused?: (status: number) => void): ReturnType<typeof put> {
    if (!this.#link) return put(this.#call, item, undefined, undefined, refused);
    return this.#cache.run(async () => {
      const accepted = await put(this.#call, item, session, this.#cache, refused);
      if (accepted) this.#cache.remember(session, item);
      return accepted;
    });
  }
  attachment(session: string, item: Parameters<typeof restore>[1]): ReturnType<typeof restore> {
    return this.#link
      ? this.#cache.fetch(session, item.digest, () => restore(this.#call, item, session, this.#cache, this.progress))
      : restore(this.#call, item, session);
  }
  readonly #call: Call;
  constructor(call: Call, cache: Attachments = new Attachments()) {
    this.#cache = cache;
    this.children = new Children(call);
    this.questions = new SideQuestions(call);
    this.#call = call;
  }

  async lease(query: unknown): Promise<boolean> {
    const q = decodeQueueLease(query);
    if (q instanceof Refusal) return false;
    const response = await this.#call("/v1/queue/lease", post(q, 5000));
    return response.status === 204;
  }

  // Only reads feed the estimator. No command can be retried here.
  async #readBody(path: string, request: unknown): Promise<{ reply: Response; text: string }> {
    const link = this.#link;
    const start = link ? performance.now() : 0;
    try {
      if (!link) {
        const reply = await this.#call(path, post(request));
        return { reply, text: reply.ok ? await reply.text() : "" };
      }
      const { reply, data } = await download(
        (signal) => this.#call(path, post(request, signal)),
        link.step.timeout_ms,
        path === "/v1/transcript" ? 2 ** 27 : 8_388_608,
        this.progress,
      );
      const text = new TextDecoder().decode(data);
      if (reply.ok) link.observe(performance.now() - start, data.byteLength);
      else if (reply.status >= 500) link.failed();
      return { reply, text };
    } catch (error) {
      link?.failed();
      throw error;
    }
  }

  async deliveryPolicy(session: string, change?: unknown): Promise<T_DeliveryPolicy | Response> {
    const q = decodePolicyRequest({ session, ...(change === undefined ? {} : { policy: change }) });
    if (q instanceof Refusal) return new Response(null, { status: 400 });
    const reply = await this.#call("/v1/delivery-policy", post(q, 5000));
    if (reply.status !== 200 && reply.status !== 409) return new Response(null, { status: 503 });
    const policy = decodeDeliveryPolicy(strictJson(await reply.text(), 1024, 4));
    if (policy instanceof Refusal || (reply.ok && q.policy !== undefined &&
        (q.policy.mode !== policy.mode || q.policy.revision + 1 !== policy.revision)))
      return new Response(null, { status: 503 });
    return reply.ok || q.policy?.mode === policy.mode ? policy : Response.json(policy, { status: 409 });
  }

  async timeDraft(raw: unknown): Promise<Answer> {
    const q = decodeTimeDraft(raw);
    if (q instanceof Refusal) return { tag: "refused", reason: "Invalid draft or time." };
    const response = await this.#call("/v1/drafts/time", post(q));
    if (response.status === 409)
      return { tag: "refused", reason: (await response.text()) === IN_TRASH ? TRASHED : "Cannot schedule this draft. Check the session and the draft." };
    if (!response.ok) return { tag: "unknown" };
    const receipt = decodeStored(strictJson(await response.text(), 4096, 8));
    return !(receipt instanceof Refusal) && receipt.session === q.session && receipt.operation === q.operation
      ? { tag: "ok", response: receipt } : { tag: "unknown" };
  }

  async reorderDrafts(raw: unknown): Promise<"saved" | "changed" | "trashed" | "unknown"> {
    const q = decodeDraftOrder(raw);
    if (q instanceof Refusal) return "changed";
    try {
      const reply = await this.#call("/v1/drafts/order", post(q));
      if (reply.status === 409) return (await reply.text()) === IN_TRASH ? "trashed" : "changed";
      if (!reply.ok) return "unknown";
      const receipt = decodeDraftOrder(strictJson(await reply.text(), 16384, 8));
      return !(receipt instanceof Refusal) && receipt.session === q.session &&
        receipt.expected === q.expected && receipt.order.length === q.order.length &&
        receipt.order.every((id, i) => q.order[i] === id) ? "saved" : "unknown";
    } catch {
      return "unknown";
    }
  }

  async moveDraft(raw: unknown): Promise<boolean | "trashed"> {
    const q = decodeMoveDraft(raw);
    if (q instanceof Refusal) return false;
    const response = await this.#call("/v1/drafts/move", post(q));
    if (response.status === 409 && (await response.text()) === IN_TRASH) return "trashed";
    if (!response.ok) return false;
    const receipt = decodeMoveDraft(strictJson(await response.text(), 4096, 8));
    return !(receipt instanceof Refusal) && receipt.session === q.session &&
      receipt.operation === q.operation && receipt.to_session === q.to_session &&
      receipt.draft.id === q.draft.id && receipt.draft.revision === q.draft.revision;
  }

  /** A failed read says nothing about the original change. Never submit it again. */
  async confirmed(session: string, operation: string): Promise<boolean> {
    const answer = await this.command({ tag: "lookup", operation, session });
    return answer.tag === "ok" && answer.response.tag === "lookup_result" &&
      answer.response.operation === operation && answer.response.record.summary.session === session;
  }

  /** A Pause or full Stop is about to leave. */
  onHold?: (session: string, operation: string) => void;
  readonly #holds = new Map<string, Promise<Hold | undefined>>();
  held(session: string): Promise<Hold | undefined> | undefined { return this.#holds.get(session); }

  async command(raw: unknown, seen?:string): Promise<Answer> {
    const request = decodeRequest(raw);
    if (request instanceof Refusal)
      return { tag: "refused", reason: `${request.field}: ${request.rule}` };
    try {
      const measured = this.#link && (request.tag === "history" || request.tag === "list" || request.tag === "drafts" || request.tag === "lookup")
        ? await this.#readBody("/v1/commands", request) : undefined;
      const init:Observed = post(request);
      const hold = (request.tag==="pause" && request.paused) || (request.tag==="stop" && !request.turn_only);
      if (hold) this.onHold?.(request.session, request.operation);
      if (hold && seen) init.observedHold = seen;
      const sending = measured?.reply ?? this.#call("/v1/commands", init);
      if (hold && seen) {
        const previous = this.#holds.get(request.session);
        this.#holds.set(request.session, Promise.resolve(sending).then(async response=>{
          const mark=response.headers.get("matrix-pause-mark");
          const last=await previous;
          return response.ok && validMark(mark) ? receipt(mark,seen,request.tag==="stop",last) : last;
        },()=>previous));
      }
      const reply = await sending;
      if (request.tag === "prompt" && confirmedTakeBack(reply, request.session, request.operation))
        return { tag: "refused", reason: "Taken back. It can never run.", takenBack: true };
      if (reply.status === 401) return { tag: "signed_out" };
      const rawReply = strictJson(measured?.text ?? await reply.text(), 8_388_608, 64);
      const body = fromService(() => decodeResponse(rawReply));
      if (body instanceof Refusal) {
        const answer = decodeCommandAnswer(rawReply);
        if (
          !(answer instanceof ContractRefusal) &&
          request.tag !== "lookup" &&
          answer.tag === "not_accepted" &&
          (reply.ok || reply.status === 409 || reply.status === 422)
        )
          return { tag: "refused", reason: clear(answer.reason) };
        return { tag: "unknown" };
      }
      if (body.tag !== "error")
        return reply.ok ? { tag: "ok", response: body } : { tag: "unknown" };
      if (request.tag === "drafts" && request.expected !== undefined && reply.status === 409 &&
          body.field === "operation" && body.rule === "this draft was changed, sent or deleted on another device")
        return { tag: "refused", reason: body.rule };
      if (request.tag === "lookup" && (reply.status === 409 || reply.status === 422)) {
        if (
          body.field === "operation" &&
          body.rule === "unavailable, inspect history before acting"
        )
          return { tag: "unknown", canStopChecking: true };
        if (
          (body.field === "operation" && body.rule === "never accepted") ||
          (body.field === "session" &&
            body.rule === "expected an existing session" &&
            String(body.value) === request.session)
        )
          return { tag: "refused", reason: "never accepted" };
        if (body.rule === "operation closed") return { tag:"refused", reason:body.rule };
      }
      return request.tag !== "lookup" && [409, 422, 507].includes(reply.status) &&
        (body.rule.startsWith("not accepted: ") || body.rule === "operation closed")
        ? { tag: "refused", reason: clear(body.rule) }
        : { tag: "unknown" };
    } catch {
      return { tag: "unknown" };
    }
  }

  /** Names for an `@`, or why there are none. Asked once, the person types again. */
  async files(session: string, query: string): Promise<Found> {
    const ask = decodeFilesAsk({ session, query });
    if (ask instanceof Refusal) return { files: [], notice: "This text is too long to search" };
    try {
      const reply = await this.#call("/v1/files", post(ask, 8000));
      const raw = strictJson(await reply.text(), 65_536, 4);
      const found = reply.ok ? fromService(() => decodeFiles(raw)) : undefined;
      if (found !== undefined && !(found instanceof Refusal)) return found;
      if (record(raw) && typeof raw["reason"] === "string")
        return { files: [], notice: raw["reason"] };
    } catch {
      /* The answer was lost or is none. */
    }
    return { files: [], notice: "File search did not answer" };
  }

  /** One answer about a checkout, or the status and the reason of the service. */
  async read<T extends object>(
    path: string,
    ask: object,
    decode: (raw: unknown) => T | Refusal,
  ): Promise<Read<T>> {
    try {
      const reply = await this.#call(path, post(ask, 12_000));
      const raw = strictJson(await reply.text(), 16_777_216, path === "/v1/extensions" ? 9 : 6);
      const value = reply.ok ? fromService(() => decode(raw)) : undefined;
      if (value !== undefined && !(value instanceof Refusal)) return { tag: "ok", value };
      if (!reply.ok && record(raw) && typeof raw["reason"] === "string")
        return { tag: "refused", status: reply.status, reason: raw["reason"] };
    } catch {
      /* The answer was lost or is none. */
    }
    return { tag: "refused", status: 503, reason: "The Machine did not answer" };
  }
  async #folders(init: RequestInit): Promise<Arranged> {
    try {
      const reply = await this.#call("/v1/folders", init);
      if (reply.status === 401)
        return { tag: "refused", reason: "Sign in again. Nothing was changed." };
      const raw = strictJson(await reply.text(), 8_388_608, 8);
      const folders = reply.ok ? fromService(() => decodeFolders(raw)) : undefined;
      if (folders !== undefined && !(folders instanceof Refusal)) return { tag: "ok", folders };
      if (reply.status === 409 && record(raw) && typeof raw["reason"] === "string")
        return { tag: "refused", reason: `Not changed: ${raw["reason"]}` };
    } catch {
      /* The answer was lost or is none. */
    }
    return { tag: "unknown" };
  }
  /** Folders and orders of the list, or undefined without a clear answer. */
  async folders(): Promise<T_Folders | undefined> {
    const { method: _, body: __, ...init } = post({});
    const answer = await this.#folders(init);
    return answer.tag === "ok" ? answer.folders : undefined;
  }
  arrange(ask: T_FolderAsk): Promise<Arranged> {
    return this.#folders(post(ask));
  }

  /** What of the Trash is gone, stays or waits how long. Without a question: only the time. */
  async trash(ask?: T_TrashAsk): Promise<Shelved> {
    const { method: _, body: __, ...read } = post({});
    try {
      const reply = await this.#call("/v1/trash", ask === undefined ? read : post(ask, 6000));
      if (reply.status === 401)
        return { tag: "refused", reason: "Sign in again. Nothing was changed." };
      const raw = strictJson(await reply.text(), 1_048_576, 6);
      const state = reply.ok ? fromService(() => decodeTrashState(raw)) : undefined;
      if (state !== undefined && !(state instanceof Refusal)) return { tag: "ok", state };
      if (reply.status === 409 && record(raw) && typeof raw["reason"] === "string")
        return { tag: "refused", reason: raw["reason"] };
    } catch {
      /* The answer was lost or is none. */
    }
    return { tag: "unknown" };
  }

  /** Newest frames without a range, older ones before a position, new ones after it. */
  async transcript(
    session: string,
    range: { readonly after?: number; readonly before?: number; readonly limit?: number },
  ): Promise<Page> {
    const first = range.before === undefined && range.after === undefined;
    const limit = first ? this.#link?.step.frames ?? 128 : 128;
    const ask = decodeTranscriptAsk({ session, limit, ...range });
    if (
      ask instanceof Refusal ||
      !newSession(session) ||
      (ask.after !== undefined && ask.before !== undefined)
    )
      throw new Error("Invalid transcript request.");
    const { reply, text } = await this.#readBody("/v1/transcript", ask);
    if (!reply.ok) throw new Error(`transcript ${String(reply.status)}`);
    const rawPage = strictJson(text, 2 ** 27, 8);
    const page = fromService(() => decodeTranscript(rawPage));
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
        // A suspended phone may resume with a half-open stream. A
        // heartbeat is due every ten seconds. Reconnect for a complete
        // listing if none arrives, even while other reads still succeed.
        const timer = setTimeout(() => {
          reader.cancel().catch(() => undefined);
        }, 20000);
        const { done, value } = await reader.read().finally(() => clearTimeout(timer));
        if (done) return;
        const lines = (rest + decoder.decode(value, { stream: true })).split("\n");
        rest = lines.pop() ?? "";
        if (rest.length > 4096) throw new Error("Watch notice too large.");
        // Every complete hint here predates the first ensuing read. Never
        // merge across a heartbeat, another session or a later network read.
        let previous: string | undefined;
        for (const line of lines) {
          const row = fromService(() => decodeNotice(strictJson(line, 4096, 3)));
          if (row instanceof Refusal || (row.session !== undefined && !newSession(row.session)))
            throw new Error("Invalid notice.");
          if (this.#link && previous !== undefined && previous === row.session) continue;
          previous = row.session;
          if (row.library === true) {
            yield "library";
            continue;
          }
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

// A continued child can have a different current call. Use the stable
// parent-scoped receipt even on a cold page, without a prior list entry.
export class CallChildren {
  observe({ parent, call, session }: T_Summary): boolean {
    return (
      parent !== undefined &&
      call !== undefined &&
      newSession(parent) &&
      newSession(session) &&
      parent !== session
    );
  }
  link(parent: string, child: string): string | undefined {
    if (
      !newSession(parent) ||
      parent === child ||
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
