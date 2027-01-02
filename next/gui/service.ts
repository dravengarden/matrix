import { isTruthy } from "./truth.ts";
import { expandPieces, openingScreen, savedTail } from "./tail.ts";
import type { OpenFirst } from "./openFirst.ts";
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
  decodeFollowAsk,
  decodeFollowed,
  decodeSearchResult,
  decodeTranscriptSearch,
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
  type T_Followed,
  type T_Folders,
  type T_DeliveryPolicy,
  type T_Response,
  type T_Request,
  type T_Listing,
  type T_RecordPage,
  type T_Summary,
  type T_TrashAsk,
} from "../crates/service/contract.generated.ts";
import type { Hits } from "../install/find-guard.ts";
import type { Page } from "./wire.ts";

/** One page of the session list. */
export const listPage = (position: number): object =>
  ({ tag: "list", ...(position === 0 ? {} : { after: { position } }) });

export type Call = (path: string, init: RequestInit) => Promise<Response>;
export type Answer =
  /** Every state with a higher number than `order` has what this command did. */
  | { readonly tag: "ok"; readonly response: T_Response; readonly order?: number }
  | { readonly tag: "refused"; readonly reason: string; readonly takenBack?: true }
  | { readonly tag: "signed_out" }
  /** No evidence either way. The caller keeps the text and shows it as unconfirmed. */
  | { readonly tag: "unknown"; readonly canStopChecking?: boolean };

function orderOf(reply: Response): { order?: number } {
  const order = Number(reply.headers.get("matrix-order") ?? NaN);
  return Number.isSafeInteger(order) ? { order } : {};
}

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
const READS = "files,commands,muted,paused,drafts,clear,tree,changes,repository,extensions,pulls,selection,calls,forked,answers,trash_kept,trash_family,login_scope,update,handoff,delivery,agent,automatic,memory_notice,queue_lease,policy_revision,context_time,pause_mark,call_notes,call_rounds,order,review_model,senders,planner,sidebar,found_by,child_states,installs,began,stopping,call_asks";
const post = (body: unknown, patience: number | AbortSignal = 15000, reads = READS): RequestInit => ({
  method: "POST",
  signal: typeof patience === "number" ? AbortSignal.timeout(patience) : patience,
  headers: { "content-type": "application/json", "matrix-reads": reads },
  credentials: "same-origin",
  cache: "no-store",
  redirect: "error",
  body: JSON.stringify(body),
});

import { saw } from "./seen.ts";
import { Covered } from "./covered.ts";
import { askedAgain, download, policy, type Link } from "./link.ts";
import { put, restore, Attachments } from "./uploads.ts";
import type { Shelved } from "./trash.ts";
/** Held by one signed-in page through reconnects. No row is used before
 * the service confirms the same person, contents and page boundaries. */
export type Listings = Map<string, {version:string; page:T_Listing}>;
// A conditional list reply has no JSON body. Only its orders are new.
// Only backwards references to literal menus on this page. Expand before
// contract validation so early list reads and conditional reads agree.
export function expandChoices(view: unknown, bytes: number): unknown {
  if (!record(view) || view["tag"] !== "listing" || !Array.isArray(view["sessions"])) return view;
  const menus = new Map<number, { value: unknown; bytes: number }>();
  for (const [i, row] of view["sessions"].entries()) {
    if (!record(row)) throw new Error("Invalid list row");
    if ("options_ref" in row) {
      const ref = row["options_ref"];
      const menu = typeof ref === "number" && menus.get(ref);
      if (!isTruthy(menu) || "options" in row || (bytes += menu.bytes) > 8_388_608)
        throw new Error("Invalid list menu reference");
      const {options_ref: _, ...literal} = row;
      view["sessions"][i] = {...literal, options: structuredClone(menu.value)};
    } else if ("options" in row) {
      const value = row["options"];
      menus.set(i, { value, bytes: new TextEncoder().encode(JSON.stringify(value)).length });
    }
  }
  return view;
}

type ReadBody = { reply: Response; text: string; listing?: unknown; tail?: Awaited<ReturnType<typeof savedTail>> | undefined };

export class Service {
  readonly children: Children;
  readonly questions: SideQuestions;
  #link: Link | undefined;
  readonly #cache: Attachments;
  progress?: () => void;
  readonly #lists: Listings;
  readonly #focus: string | undefined;
  readonly #priority: OpenFirst | undefined;
  readonly #listing = new Map<string, Promise<Answer>>();
  readonly versions: WeakMap<T_RecordPage, string> = new WeakMap();
  #lastByte = 0;
  readonly #heard = () => {
    this.#lastByte = Date.now();
    this.progress?.();
  };

  configure(offers: unknown): void {
    this.#link = policy(offers);
  }

  get weak(): boolean { return this.#link?.weak === true; }
  get adaptive(): boolean {
    return this.#link !== undefined;
  }
  upload(session: string, item: Parameters<typeof put>[1], refused?: (status: number) => void, cancel?: AbortSignal): ReturnType<typeof put> {
    if (this.#link == null) return put(this.#call, item, undefined, undefined, refused, cancel);
    return this.#cache.run(async () => {
      const accepted = await put(this.#call, item, session, this.#cache, refused, cancel);
      if (accepted) this.#cache.remember(session, item);
      return accepted;
    });
  }
  attachment(session: string, item: Parameters<typeof restore>[1]): ReturnType<typeof restore> {
    return this.#link != null
      ? this.#cache.fetch(session, item.digest, () => restore(this.#call, item, session, this.#cache, this.progress))
      : restore(this.#call, item, session);
  }
  readonly #call: Call;
  readonly tailScope: (() => string | undefined) | undefined;
  constructor(call: Call, cache: Attachments = new Attachments(), belongs?: (reply: Response) => void, lists: Listings = new Map(), focus?:string, priority?: OpenFirst, tailScope?: () => string | undefined) {
    this.#priority = priority;
    this.tailScope = tailScope;
    this.#focus = focus;
    this.#lists = lists;
    this.#belongs = belongs;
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

  /** Answers asked for before their question is due, each for one use. */
  #early = new Map<string, Promise<ReadBody>>();

  /** Asks now for a read that is about to follow, so that the two do not wait
   *  for each other. `call` may be the plain network before the sign-in is
   *  known here: the service checks it for every request, and nobody takes the
   *  answer before the page knows it too. */
  early(path: "/v1/commands" | "/v1/transcript", raw: unknown, brief = false, call: Call = this.#call, cancel?: AbortSignal, purpose?: string): Promise<ReadBody> | undefined {
    const request = path === "/v1/transcript" ? decodeTranscriptAsk(raw) : decodeRequest(raw);
    if (request instanceof Refusal) return undefined;
    const key = path + JSON.stringify(request);
    const known = this.#early.get(key);
    if (known !== undefined) return known;
    const read = () => this.#readBody(path, request, brief, call, cancel, purpose);
    const answer = path === "/v1/transcript" ? this.#ahead(read) : read();
    answer.catch(() => undefined);
    this.#early.set(key, answer);
    cancel?.addEventListener("abort", () => {
      if (this.#early.get(key) === answer) this.#early.delete(key);
    }, { once: true });
    // Pages of a conversation can be large. Few wait, the oldest goes.
    const pages = [...this.#early.keys()].filter((name) => name.startsWith("/v1/transcript"));
    if (pages.length > 12 && pages[0] !== undefined) this.#early.delete(pages[0]);
    return answer;
  }
  #reading = 0;
  readonly #waiting: (() => void)[] = [];
  /** The service reads four pages at once for a person. One place stays free
   *  for what is wanted now. */
  async #ahead<T>(read: () => Promise<T>): Promise<T> {
    if (this.#reading < 3) this.#reading++;
    else await new Promise<void>((resolve) => this.#waiting.push(resolve));
    try {
      return await read();
    } finally {
      const next = this.#waiting.shift();
      if (next != null) next();
      else this.#reading--;
    }
  }
  #walked = new Set<number>();
  /** The list beginning at `position`, page after page, before anyone asks. */
  earlyList(position: number, call: Call = this.#call): void {
    if (this.#walked.has(position)) return;
    this.#walked.add(position);
    const page = listPage(position);
    const key = "/v1/commands" + JSON.stringify(decodeRequest(page));
    void ((this.early("/v1/commands", page, false, call)?.then(({ reply, text, listing }) => {
      // After consumption the regular walk owns the next request.
      if (!this.#early.has(key)) return;
      const answer: unknown = reply.ok ? listing ?? strictJson(text, 8_388_608, 64) : undefined;
      const next = record(answer) && record(answer["next"]) ? answer["next"]["position"] : undefined;
      if (typeof next === "number" && next > position) this.earlyList(next, call);
    })) ?? Promise.resolve()).catch(() => undefined);
  }
  /** What another one asked for before this one was there, and still asks. */
  adopt(other: Service): void {
    other.progress = this.#heard;
    this.#early = other.#early;
    this.#walked = other.#walked;
  }
  #directory(): Promise<void> | undefined {
    return isTruthy(this.#focus) && newSession(this.#focus) ? this.#priority?.directory() : undefined;
  }

  earlyFolders(call: Call = this.#call): void {
    if (this.#early.has("folders")) return;
    const read = async () => {
      const { method: _, body: __, ...init } = post({});
      const reply = await call("/v1/folders", init);
      return { reply, text: await reply.text() };
    };
    const wait = this.#directory();
    const answer = wait != null ? wait.then(read) : read();
    answer.catch(() => undefined);
    this.#early.set("folders", answer);
  }
  /** The newest frames and the state of a conversation that is about to open.
   *  Before the offers arrive there is no throughput estimate for `limit`. */
  earlyConversation(session: string, limit = 32, call?: Call, cancel?: AbortSignal): void {
    this.early("/v1/commands", { tag: "history", session }, true, call, cancel)?.catch(() => undefined);
    if (!this.expects(session))
      this.early("/v1/transcript", { session, limit }, false, call, cancel)?.catch(() => undefined);
  }
  /** Whether the newest frames of a session were asked for already. */
  expects(session: string): boolean {
    return this.#expected(session) !== undefined;
  }
  #expected(session: string): number | undefined {
    return [32,64,128].find(limit => this.#early.has("/v1/transcript" + JSON.stringify(decodeTranscriptAsk({ session, limit }))));
  }
  /** How many of the newest frames the first read asks for. */
  tail(session: string): number {
    return this.#expected(session) ?? this.#link?.step.frames ?? 128;
  }
  /** What nobody has taken is too old for a later question. */
  forget(): void {
    this.#early.clear();
    this.#walked.clear();
  }
  /** Pages after a position say how far the conversation went when they were
   *  asked for. One that a failed read left behind may say too little by now. */
  fresh(session: string): void {
    for (const key of this.#early.keys())
      if (key.startsWith("/v1/transcript") && key.includes(`"session":${JSON.stringify(session)}`) && key.includes('"after"'))
        this.#early.delete(key);
  }
  readonly covered: Covered = new Covered();
  /** The number of the newest notice of each session. */
  readonly noticed: Map<string, number> = new Map();
  /** Throws if an answer is not of the ledger of the line that takes it. */
  readonly #belongs: ((reply: Response) => void) | undefined;
  async #take(key: string, fresh = false): Promise<ReadBody | undefined> {
    const answer = this.#early.get(key);
    this.#early.delete(key);
    if (fresh) return undefined;
    const found = await answer?.catch(() => undefined);
    // It may have been asked before there was a line, of another ledger even.
    if (found != null) this.#belongs?.(found.reply);
    return found?.reply.ok === true ? found : undefined;
  }

  /** Whether somebody still waits for what is read here. */
  wanted: () => boolean = () => true;
  // Only reads feed the estimator. No command can be retried here.
  async #readBody(path: string, request: unknown, brief = false, call = this.#call, cancel?: AbortSignal, purpose?: string): Promise<ReadBody> {
    const link = this.#link;
    const list = record(request) && request["tag"] === "list";
    if (list && this.#priority !== undefined && cancel === undefined) {
      const wait = this.#directory();
      if (wait != null) await wait;
      return this.#priority.background(signal => this.#readBody(path, request, brief, call, signal));
    }
    cancel?.throwIfAborted();
    const reads = path === "/v1/transcript" ? READS + ",text_runs,complete64,screen160" : brief ? READS + ",brief,queue_only,versions" : list ? READS + ",versions,recent,choices_once" : READS;
    const tail = this.tailScope != null && path === "/v1/transcript" && record(request) &&
      request["before"] === undefined && request["after"] === undefined && typeof request["session"] === "string"
      ? await savedTail(request["session"],this.tailScope()) : undefined;
    cancel?.throwIfAborted();
    const known = list ? this.#lists.get(JSON.stringify(request)) : undefined;
    const start = link != null ? performance.now() : 0;
    try {
      const { reply, data } = await askedAgain(() => download(
        (signal) => {
          const init = post(request, cancel != null ? AbortSignal.any([signal, cancel]) : signal, reads);
          const headers = new Headers(init.headers);
          if ((tail?.hint != null && tail?.hint !== "")) headers.set("matrix-tail",tail.hint);
          if (known != null) headers.set("matrix-known", known.version);
          if (list && isTruthy(this.#focus) && /^n-[a-zA-Z0-9_.:-]{1,126}$/.test(this.#focus))
            headers.set("matrix-focus", this.#focus);
          return call(path, { ...init, headers, ...(purpose === undefined ? {} : { purpose }) });
        },
        link?.step.timeout_ms ?? 15000,
        path === "/v1/transcript" ? 2 ** 27 : 8_388_608,
        this.#heard,
        list,
      ), () => cancel?.aborted !== true && this.wanted());
      if (known != null && reply.status === 204 && reply.headers.get("matrix-version") === known.version) {
        const raw = reply.headers.get("matrix-orders");
        const orders = (raw != null && raw !== "") ? raw.split(",") : [];
        if (orders.length !== known.page.sessions.length) throw new Error("Missing list orders");
        const sessions = known.page.sessions.map(({trash_waited_ms: _waited, ...row}, i) => {
          const times = orders[i];
          if ((times == null || times === "") || !/^\d+\/\d+(?:\/\d+)?$/.test(times)) throw new Error("Invalid list orders");
          const [order, changed_ms, waited] = times.split("/").map(Number);
          return { ...row, order, changed_ms, ...(waited === undefined ? {} : { trash_waited_ms: waited }) };
        });
        // Keep the normal contract decoder, including the bounds on every
        // new order. Avoid writing and parsing all unchanged model menus.
        return { reply, text: "", listing: { ...known.page, sessions } };
      }
      const text = new TextDecoder().decode(data);
      if (reply.ok) link?.observe(performance.now() - start, data.byteLength);
      else if (reply.status >= 500) link?.failed();
      if (list && reply.ok)
        return { reply, text, listing: expandChoices(strictJson(text, 8_388_608, 64), data.byteLength) };
      return { reply, text, tail };
    } catch (error) {
      if (cancel?.aborted !== true) link?.failed();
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
    if (response.status === 409) {
      const reason = await response.text();
      if (reason === "Matrix already accepted this draft for sending. Check the queue or conversation.")
        return { tag: "refused", reason };
      return { tag: "refused", reason: reason === IN_TRASH ? TRASHED : "Cannot schedule this draft. Check the session and the draft." };
    }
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

  /** `brief` leaves out the answers of a history. The conversation has them. */
  async command(raw: unknown, seen?:string, brief = false, fresh = false, cancel?: AbortSignal): Promise<Answer> {
    const request = decodeRequest(raw);
    if (request instanceof Refusal)
      return { tag: "refused", reason: `${request.field}: ${request.rule}` };
    if (request.tag !== "list") return this.#command(request, seen, brief, fresh, cancel);
    const key = JSON.stringify(request);
    const active = this.#listing.get(key);
    if (active != null) return active;
    const reading = this.#command(request, seen, brief, fresh).finally(() => this.#listing.delete(key));
    this.#listing.set(key, reading);
    return reading;
  }

  async #command(request: T_Request, seen: string | undefined, brief: boolean, fresh: boolean, cancel?: AbortSignal): Promise<Answer> {
    try {
      const reading = request.tag === "history" || request.tag === "list" || request.tag === "drafts" || request.tag === "lookup";
      const measured = !reading ? undefined :
        await this.#take("/v1/commands" + JSON.stringify(request), fresh || (request.tag === "history" && !brief)) ??
        (this.#link != null || brief || request.tag === "list" ? await this.#readBody("/v1/commands", request, brief, this.#call, cancel) : undefined);
      const init:Observed = post(request);
      const hold = (request.tag==="pause" && request.paused) || (request.tag==="stop" && request.turn_only !== true);
      if (hold) this.onHold?.(request.session, request.operation);
      if (hold && (seen != null && seen !== "")) init.observedHold = seen;
      const sending = measured?.reply ?? this.#call("/v1/commands", init);
      if (hold && (seen != null && seen !== "")) {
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
      const rawReply = measured?.listing ?? strictJson(measured?.text ?? await reply.text(), 8_388_608, 64);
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
      const version = reply.headers.get("matrix-version");
      if (reply.ok && (version != null && version !== "") && /^[a-f0-9]{64}$/.test(version)) {
        if (body.tag === "listing" && request.tag === "list") {
          if (this.#lists.size >= 128 && !this.#lists.has(JSON.stringify(request))) {
            const oldest = this.#lists.keys().next().value;
            if (oldest !== undefined) this.#lists.delete(oldest);
          }
          this.#lists.set(JSON.stringify(request), {version, page: body});
          this.covered.page(request.after?.position ?? 0, reply);
        }
        if (body.tag === "record" && brief) this.versions.set(body, version);
      }
      if (body.tag !== "error")
        return reply.ok ? { tag: "ok", response: body, ...orderOf(reply) } : { tag: "unknown" };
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
  async #folders(init: RequestInit, early?: ReadBody): Promise<Arranged> {
    try {
      const reply = early?.reply ?? await this.#call("/v1/folders", init);
      if (reply.status === 401)
        return { tag: "refused", reason: "Sign in again. Nothing was changed." };
      const raw = strictJson(early?.text ?? await reply.text(), 8_388_608, 8);
      const folders = reply.ok ? fromService(() => decodeFolders(raw)) : undefined;
      this.covered.folders(reply);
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
    const answer = await this.#folders(init, await this.#take("folders"));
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
    cancel?: AbortSignal,
  ): Promise<Page> {
    const first = range.before === undefined && range.after === undefined;
    const limit = first ? this.tail(session) : range.before !== undefined ? this.#link?.step.frames ?? 128 : 128;
    const ask = decodeTranscriptAsk({ session, limit, ...range });
    if (
      ask instanceof Refusal ||
      !newSession(session) ||
      (ask.after !== undefined && ask.before !== undefined)
    )
      throw new Error("Invalid transcript request.");
    const { reply, text, tail } = await this.#take("/v1/transcript" + JSON.stringify(ask)) ??
      await this.#readBody("/v1/transcript", ask, false, this.#call, cancel);
    if (!reply.ok) throw new Error(`transcript ${String(reply.status)}`);
    const packet = strictJson(text, 2 ** 27, 8);
    const screen = first && ask.limit === 32 && text.length <= 12 * 1024
      ? openingScreen(packet) : undefined;
    const raw = expandPieces(packet);
    const rawPage = tail != null ? tail.expand(raw) : raw;
    const page = screen ?? fromService(() => decodeTranscript(rawPage));
    if (
      page instanceof Refusal ||
      page.events.length > (screen != null ? 160 : 128) ||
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
    // A saved overlap can name at most the newest ordinary packet.
    tail?.remember({ events: page.events.slice(-128) });
    return page;
  }

  /** Words in a whole conversation, newest first. */
  async search(session: string, text: string, before: number | undefined, signal: AbortSignal): Promise<Hits> {
    const ask = decodeTranscriptSearch({ session, text, ...(before === undefined ? {} : { before }) });
    if (ask instanceof Refusal) throw new Error("Invalid search.");
    const reply = await this.#call("/v1/transcript/search", post(ask, AbortSignal.any([signal, AbortSignal.timeout(20_000)])));
    if (!reply.ok) throw new Error(`search ${String(reply.status)}`);
    const body = await reply.text();
    const result = fromService(() => decodeSearchResult(strictJson(body, 1_048_576, 8)));
    if (result instanceof Refusal) throw new Error("Invalid search result.");
    return result;
  }

  /** A conversation as it grows, beginning behind `after`. It ends without a word when
   *  the service cannot vouch for the next line: the caller then reads. */
  async *follow(session: string, after: number, finished: number | undefined, signal: AbortSignal, heard?: () => void, version?: string): AsyncGenerator<T_Followed> {
    const ask = decodeFollowAsk({ session, after, ...(finished === undefined ? {} : { finished }) });
    if (ask instanceof Refusal) throw new Error("Invalid request.");
    const init = post(ask, signal, READS + ",brief,queue_only");
    const headers = new Headers(init.headers);
    if ((version != null && version !== "")) headers.set("matrix-known", version);
    const reply = await this.#call("/v1/transcript/follow", {...init, headers});
    if (!reply.ok || reply.body === null) throw new Error(`follow ${String(reply.status)}`);
    const reader = reply.body.getReader();
    const decoder = new TextDecoder("utf-8", { fatal: true });
    let parts: string[] = [];
    try {
      for (;;) {
        const { done, value } = await reader.read();
        if (done) return;
        this.#heard();
        heard?.();
        const [first = "", ...lines] = decoder.decode(value, { stream: true }).split("\n");
        parts.push(first);
        for (const next of lines) {
          const line = parts.join("");
          parts = [next];
          const row = fromService(() => decodeFollowed(strictJson(line, 2 ** 27, 16)));
          if (row instanceof Refusal) throw new Error("Invalid line.");
          yield row;
        }
      }
    } finally {
      await reader.cancel();
    }
  }

  /** How old the state is that the service shows, by its last beat. */
  ageMs = 0;
  /** Names of sessions, `library`, `beat` for a sign of life, null for the rest. */
  async *watch(signal: AbortSignal): AsyncGenerator<string | null,void> {
    const reply = await this.#call("/v1/watch", post({}, signal, READS + ",beat,age"));
    if (!reply.ok || reply.body === null) throw new Error(`watch ${String(reply.status)}`);
    const reader = reply.body.getReader();
    const decoder = new TextDecoder("utf-8", { fatal: true });
    let rest = "";
    let greeting = true;
    try {
      for (;;) {
        // A suspended phone may resume with a half-open stream, and WebKit may
        // not tell of an end. A heartbeat is due every ten seconds. One that is
        // late can wait on a busy line behind other answers, but not behind the
        // answer to a question that was asked later: then the watch is dead.
        const since = Date.now();
        const asked = new AbortController();
        const cancel = (): void => { reader.cancel().catch(() => undefined); };
        let timer = setTimeout(() => {
          this.#call("/v1/me", { signal: asked.signal }).then(reply => reply.text())
            .then(() => { if (!asked.signal.aborted) cancel(); }, () => undefined);
          timer = setTimeout(() => {
            if (this.#lastByte > since) timer = setTimeout(cancel, 20000);
            else cancel();
          }, 8000);
        }, 12000);
        const { done, value } = await reader.read().finally(() => {
          clearTimeout(timer);
          asked.abort();
        });
        if (done) return;
        const lines = (rest + decoder.decode(value, { stream: true })).split("\n");
        rest = lines.pop() ?? "";
        if (rest.length > 4096) throw new Error("Watch notice too large.");
        // Every complete hint here predates the first ensuing read. Never
        // merge across a heartbeat, another session or a later network read.
        const batch = lines.map(line => {
          const row = fromService(() => decodeNotice(strictJson(line, 4096, 3)));
          if (row instanceof Refusal || (row.session !== undefined && !newSession(row.session)))
            throw new Error("Invalid notice.");
          return row;
        });
        let previousList = false;
        for (const [index, row] of batch.entries()) {
          const list = row.session === undefined && row.beat !== true && row.library !== true;
          if (list && previousList) continue;
          // The first hint opens the watch. A list prefetched before
          // that greeting still needs the subsequent refresh.
          previousList = list && !greeting;
          // It says the order as a beat to a page that knows the word.
          if (greeting && row.session === undefined) this.covered.greeting(row.order);
          greeting = false;
          if (row.session !== undefined && row.order !== undefined)
            this.noticed.set(row.session, Math.max(row.order, this.noticed.get(row.session) ?? 0));
          // Yield the last member so the handler sees the whole group's order.
          if (this.#link != null && row.session !== undefined && batch[index + 1]?.session === row.session) continue;
          saw(row.order);
          if (row.beat === true) this.ageMs = row.age_ms ?? 0;
          yield row.beat === true ? "beat" : row.library === true ? "library" : row.session ?? null;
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
}
