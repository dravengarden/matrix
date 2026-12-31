import { waitStep } from "./waitStep.ts";
import { forgetTail } from "./tail.ts";
import type { Hits } from "../install/find-guard.ts";
import { watchMissingWorker } from "./missingWorker.ts";
import { paidReturn, PaidReturns, decide } from "./paid.ts";
import { mayRepeat } from "./resend.ts";
import { follows } from "./holds.ts";
import { NEVER_READ, pressed, pressedAt, Presses } from "./pressed.ts";
import { questionPages, type PageRequest } from "./pages.ts";
import { ANSWER_LIMIT, decisionId } from "./questions.ts";
import { fileLink } from "./fileLinks.ts";
import { ReplyRanges } from "./documents.ts";
import { ReviewState } from "./reviewState.ts";
import { branches } from "./branches.ts";
import { accountOf, machineName } from "./names.ts";
import { updateMeta, updateProvider } from "./providerUpdate.ts";
import { delivery } from "./delivery.ts";
import { deliveryAttempt, endDelivery, launchAction, recoverLaunch, reload } from "./reload.ts";
import { Actions, queuedEnd, status, type Outcome } from "./actions.ts";
import { answerCalls, type Placed } from "./called.ts";
import { Checkout } from "./checkout.ts";
import { Commands, completionUpdate } from "./commands.ts";
// The GUI keeps its connection code. This object stands where its server line was
// and answers from the new service instead.
import { submitKey } from "./reviewSubmit.ts";
import { explain } from "./explain.ts";
import type { Drawn } from "./providerMarks.ts";
import { array, record } from "../crates/service/contract.generated.ts";
import { LATER } from "./held.ts";
import { fork, lineage, type Copied } from "./fork.ts";
import { agentId, homes, inventory, placeIn, places, type Told } from "./placements.ts";
import { editFields, QueueLeases } from "./queueLease.ts";
import { pageEdit, queueFrame, sameParts } from "./pageQueue.ts";
import { editQueue, inOrder, queueOffer, type Edit, type Edited } from "./queue.ts";
import { arranges, Folders } from "./folders.ts";
import { listMessage, SessionList } from "./sessionList.ts";
import { change, details, type Change, type Changed } from "./manage.ts";
import { prepare, PromptProblem, UnavailablePicture } from "./uploads.ts";
import { gone, keepFor, purge, TrashView, waits } from "./trash.ts";
import type {
  T_Approval,
  T_Draft,
  T_Entry,
  T_Followed,
  T_GoneItem,
  T_Response,
  T_RecordPage,
  T_PageCursor,
  T_Summary,
} from "../crates/service/contract.generated.ts";
import { acknowledged, CallChildren, listPage, newSession, Service, TRASHED, type Answer, type Call, type Found } from "./service.ts";
import {
  type Json,
  type Envelope,
  type Frame,
  type Page,
  Projection,
  shown,
  edgeKey,
  priorEdges,
} from "./wire.ts";

const WRONG_TARGET = "Check the open conversation. Nothing was sent.";
function promptMatches(
  receipt: T_Response | undefined, session: string, operation: string, text: unknown, refs: readonly unknown[],
): boolean {
  return receipt?.tag === "lookup_result" && receipt.operation === operation &&
    receipt.record.summary.session === session &&
    receipt.record.items.some(item => item.prompt === operation && item.text === text &&
      JSON.stringify(item.content ?? []) === JSON.stringify(refs));
}

type Send = (message: Json) => void;
/** The drafts at one count of their changes, with the rows the GUI has of them. */
interface Drafts {
  readonly changes: number;
  readonly incomplete: ReadonlySet<string>;
  readonly items: readonly T_Draft[];
  readonly rows: readonly Json[];
}
const NO_DRAFTS: Drafts = { changes: 0, incomplete: new Set(), items: [], rows: [] };
interface DraftSave {
  readonly source: T_Draft | undefined;
  savedRevision?: number;
}

interface Known {
  searchBudget?: { pages: number; bytes: number };
  /** Last transcript position handed to the GUI. */
  position: number;
  projection: Projection;
  pending: Promise<void>;
  control: Promise<void>;
  hold: number;
  resumed?: { mark:string; hold:number };
  savedEdits: Set<string>;
  refusedSteers: Set<string>;
  notices: Map<string, T_Entry>;
  /** What other sessions added to a running turn. */
  added: Set<string>;
  memoryNotice?: string;
  missedDrafts?: string;
  record: T_RecordPage | undefined;
  /** The state the page shows of the session, from the list or a record. */
  shown?: T_Summary;
  /** Changes that a read still owes, and how many of them reads have brought. */
  owed: number;
  paid: number;
  settling: boolean;
  /** Where the conversation was cleared. Nothing before it is shown again. */
  cleared: number;
  readonly awaiting: Map<string, string>;
  /** Prompts the conversation has shown, the newest last. */
  readonly echoed: Set<string>;
  /** Accepted prompts the worker has and the conversation does not show yet. */
  readonly unseen: Set<string>;
  drafts: Drafts;
  readonly saving: Map<string, DraftSave>;
  /** The last report of the worker, and when a compaction made it history. */
  context: { readonly usage?: Json; readonly compacted?: number };
  /** Whether it reported since the last compaction began. */
  reported: boolean;
  options: unknown;
  /** The first pages of the history, while all in them is delivered. */
  finished?: { readonly after: T_PageCursor; readonly items: readonly T_Entry[] };
  /** The options last handed to the GUI, as text. */
  told: string | undefined;
}

/** Whether the service knew less when it wrote this state than for the other. */
const older = (row: T_Summary, than: T_Summary | undefined): boolean =>
  row.order !== undefined && than?.order !== undefined && row.order < than.order;
const unnumbered = (row: T_Summary | undefined): string => JSON.stringify({ ...row, order: undefined, review_model: undefined });

/** The stream of the conversation that is seen. */
interface Growing {
  readonly session: string;
  readonly end: AbortController;
  /** All changes up to this number have come. */
  covered: number;
  /** The state of the messages it told last. */
  record?: T_RecordPage;
  /** Runs while a notice waits for its line. */
  timer?: ReturnType<typeof setTimeout>;
  waitingForFirst?: boolean;
}

const waitingApproval = (item: T_Entry): T_Approval | undefined => {
  if (item.state.tag === "running") return item.state.approval;
  return item.state.tag === "waiting" && item.state.reason.tag === "approval"
    ? item.state.reason
    : undefined;
};
/**
 * The service names a question by a token. An ID that is no token, such as one
 * in JSON quotes, is named by its digest: the same rule as `question_key` there.
 */
export const questionKey = async (raw: unknown): Promise<string | undefined> => {
  if (typeof raw !== "string") return undefined;
  if (/^[A-Za-z0-9][A-Za-z0-9_.:-]{0,127}$/.test(raw) && !raw.startsWith("acp-")) return raw;
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(raw));
  return "acp-" + Array.from(new Uint8Array(digest), (b) => b.toString(16).padStart(2, "0")).join("");
};
/** The one refusal of the service that asks for the same command again. */
const BUSY = "not accepted: session busy, retry with the same operation ID";
/** The GUI puts the content of a form behind its option, the service takes it apart. */
const chosen = (
  options: readonly string[],
  given: unknown,
): { readonly option: string; readonly answer?: string } | undefined => {
  if (typeof given !== "string") return undefined;
  const matches = options.filter(option => option === given || decisionId(option) === given);
  if (matches.length > 1) return undefined;
  if (matches[0] !== undefined) return { option: matches[0] };
  return given.startsWith("accept:") && options.includes("accept")
    ? { option: "accept", answer: given.slice("accept:".length) }
    : undefined;
};
const updateOf = (envelope: Envelope): unknown =>
  envelope.kind === "update" ? envelope.update["sessionUpdate"] : undefined;
const active = (item: T_Entry): boolean =>
  item.state.tag === "running" ||
  item.state.tag === "sending" ||
  waitingApproval(item) !== undefined;
const queued = (item: T_Entry): boolean =>
  item.state.tag === "held" ||
  (item.state.tag === "waiting" &&
    item.state.reason.tag !== "approval" &&
    item.state.reason.tag !== "unknown");
const unclear = (item: T_Entry): boolean =>
  item.state.tag === "unknown" ||
  (item.state.tag === "waiting" && item.state.reason.tag === "unknown");
// Explicit queue decisions have moved=true (a separate draft exists) or
// moved=false (discarded). Keep recoverable text with no such decision.
const kept = (item: T_Entry): boolean =>
  !paidReturn(item) && item.state.tag === "kept" && item.origin === undefined && item.moved === undefined;
// Omit failed previews only. The original service records retain every reference.
async function previews(service: Service, session: string, content: T_Draft["content"]) {
  const parts = await Promise.all((content ?? []).map(async (part) => {
    try {
      return await service.attachment(session, part);
    } catch (error) {
      if (!(error instanceof UnavailablePicture)) throw error;
      return undefined;
    }
  }));
  return { content: parts.filter((part) => part !== undefined), unavailable: parts.includes(undefined) };
}

const row = async (item: T_Entry, service: Service, session: string): Promise<Json> => {
  const kept = item.state.tag === "kept";
  const reason = item.state.tag === "kept" || item.state.tag === "held"
    ? item.state.reason
    : item.state.tag === "waiting" && item.state.reason.tag === "unavailable"
      ? item.state.reason.reason
      : undefined;
  const { content, unavailable } = await previews(service, session, item.content);
  const detail = unavailable ? [reason, "Attachment unavailable"].filter(Boolean).join(" · ") : reason;
  return {
    id: item.prompt,
    text: item.text,
    content,
    ...(detail === undefined ? {} : kept ? { kept_reason: detail } : { wait_reason: detail }),
    ...(item.origin === undefined
      ? { cmid: item.prompt, origin: item.from_session === undefined ? { kind: "owner" } : { kind: "peer", from_session: item.from_session } }
      : { origin: { kind: "cowboy", source: "call" } }),
  };
};

/** What the Machine settles by itself within seconds, in the words of the old
 *  page (src/core/wait_reason.rs). Every other refusal of the floor needs a person. */
const NETWORK_WAIT: ReadonlyMap<string, string> = new Map([
  ["Machine disconnected", "waiting for Machine connection"],
  ["Waiting for a signed floor observation", "waiting for the Machine network check"],
  ["The Machine withdrew its floor observation", "waiting for the Machine network check"],
  ["The floor observation is stale or the clocks disagree", "waiting for the Machine network check"],
]);

// A doubtful send is neither a draft nor a queued prompt. Keep its text
// beside the warning without making it available to the queue dispatcher.
function waitingReason({ state, text, origin }: T_Entry): string[] {
  if (origin !== undefined && state.tag === "kept")
    return ["Call notice retained. " + state.reason + " " + text];
  const evidence = state.tag === "waiting" ? state.reason : state;
  switch (evidence.tag) {
    case "unknown":
      return ["Delivery unconfirmed. Check before sending again. " + text];
    case "kept":
      // A completed withdrawal is history, not a resource wait. The retained
      // text and its reason still belong in Drafts. Preserve all other holds.
      return evidence.reason === "Paid prompt handled by a person." || evidence.reason === "Paid prompt not sent." ||
        evidence.reason === "Removed from the queue by a person." ||
        evidence.reason === "Moved to drafts by a person." ? [] : [evidence.reason];
    case "held":
    case "unavailable":
      return [evidence.reason];
    case "queued":
    case "approval":
    case "delivered":
    case "sending":
    case "running":
    case "ended":
      return [];
  }
}

type Receipts = Pick<Storage, "getItem" | "setItem"> & Partial<Pick<Storage, "removeItem">>;

/** As long as the page keeps a text that left the queue without a trace. */
const ECHO_MS = 8000;

class DraftRevisionChanged extends Error {}


/** Requests for the list at one time. */
const AT_ONCE = 6;
/** Numbers only. The store is the device's, or none. */
export class Pages {
  #last: readonly number[] = [];
  readonly #store: { load(): string | null; save(text: string): void } | undefined;
  constructor(store?: { load(): string | null; save(text: string): void }) {
    this.#store = store;
  }
  read(): readonly number[] {
    if (this.#last.length > 0 || this.#store === undefined) return this.#last;
    try {
      const raw: unknown = JSON.parse(this.#store.load() ?? "[]");
      if (array(raw) && raw.length <= 100 && raw.every((n): n is number => Number.isSafeInteger(n) && Number(n) > 0))
        this.#last = raw;
    } catch {
      /* The first page then names the next one. */
    }
    return this.#last;
  }
  write(pages: readonly number[]): void {
    this.#last = pages;
    try {
      this.#store?.save(JSON.stringify(pages));
    } catch {
      /* A guess that is not kept costs a wait, nothing else. */
    }
  }
}

// Pins, questions, widgets and their answers can change at a fixed
// position. Only ordinary conversation text and turn markers qualify.
function plainTail(session: string, page: Page): boolean {
  let left = 128 * 1024;
  return page.events.length > 0 && page.events.every(frame => {
    left -= frame.frame.length;
    if (left < 0 || frame.card || frame.answer) return false;
    const row = shown(session, frame);
    if (row.tag !== "envelope") return false;
    const event = row.envelope;
    if (event.kind === "turn_end" || event.kind === "lifecycle") return true;
    const kind = updateOf(event);
    return kind === "agent_message_chunk" || kind === "agent_thought_chunk" ||
      (kind === "user_message_chunk" && frame.prompt !== undefined);
  });
}

export class Matrix {
  readonly #receipts: Receipts | undefined;
  readonly #service: Service;
  get weak(): boolean { return this.#service.weak; }
  get children(): Service["children"] { return this.#service.children; }
  #searching: Promise<Found> | undefined;
  #wanted: object | undefined;
  readonly #actions: Actions;
  #branches = false;
  #observeChildren = false;
  readonly checkout: Checkout;
  readonly replies: ReplyRanges = new ReplyRanges();
  readonly #folders: Folders;
  #reload = false;
  #updates=false;
  #automatic=false;
  readonly #commands: Commands;
  readonly #sessions = new Map<string, Known>();
  readonly #children = new CallChildren();
  readonly #opened = new Set<string>();
  // The reader may finish before the directory admits this same connection.
  // Keep at most its first small page for the one ensuing bootstrap.
  #opening: { session: string; page: Page } | undefined;
  #deletes = false;
  #library = false;
  readonly #trash: TrashView;
  readonly #deleted = new Map<string, T_GoneItem>();
  readonly #pending = new Map<string, string>();
  #leases: QueueLeases | undefined;
  #steerSource = false;
  readonly #submissions = new Map<string, {
    tail: Promise<boolean>;
    operations: Set<string>;
  }>();
  readonly #posted = new Set<string>();
  readonly #settling = new Set<string>();
  // Joined sessions keep tabs on the page. Seed the old capability flag
  // once, never replay an empty workspace on reconnect or refresh.
  readonly #reviewReady = new Set<string>();
  #review(row: T_Summary, send: Send): void {
    if (this.#reviewReady.has(row.session)) return;
    this.#reviewReady.add(row.session);
    send(this.review.seed(row.session, !!row.tree && !row.changes));
  }
  readonly #list = new SessionList();
  #generation = 0;
  #revision = 0;
  #choice: unknown;
  #machineRows: unknown;
  #machineOffer: Json | undefined;
  refreshMachines: (() => void) | undefined;
  readonly #titles = new Map<string,string>();
  readonly #locations = new Map<string, Json>();
  #places: ReadonlyMap<string, string> = new Map();
  #homes: ReadonlyMap<string, string> = new Map();
  #version = Date.now();
  #send: Send | undefined;
  readonly settleMs: number;
  readonly sendingMs: number;
  readonly busyMs: number;
  readonly review: ReviewState;
  readonly #presses: Presses | undefined;

  constructor(
    service: Service,
    receipts?: Receipts,
    settleMs = 1000,
    busyMs = 300,
    review: ReviewState = new ReviewState(),
    sendingMs = 10_000,
    presses?: Presses,
  ) {
    this.#presses = presses;
    if (presses) service.onHold = (session, operation) => presses.hold(session, operation);
    this.settleMs = settleMs;
    // A lookup tick is not a deadline for worker evidence.
    this.sendingMs = sendingMs;
    this.busyMs = busyMs;
    this.review = review;
    this.#receipts = receipts;
    this.#trash = new TrashView(
      () => this.#receipts ?? (typeof window === "undefined" ? undefined : window.localStorage),
    );
    this.#service = service;
    // The watch can be waiting behind this session's serial read. Real
    // incoming bytes also prove liveness, without another network request.
    let heard = performance.now();
    service.progress = () => {
      this.progress?.();
      if (performance.now() - heard < 5000) return;
      heard = performance.now();
      this.#send?.({ type: "ping" });
    };
    this.#actions = new Actions(service);
    this.checkout = new Checkout(
      service,
      (session) => this.#actions.checkout(session),
      (session, query) => this.files(session, query),
    );
    this.#folders = new Folders(service, (message) => this.#send?.(message));
    this.#trash.folders = () => {
      const shelf = this.#folders.trashSnapshot();
      // A deleted session leaves its folder with no news of the folder itself.
      return shelf && { ...shelf, places: shelf.places.filter((p) => !this.#deleted.has(p.session)) };
    };
    this.#commands = new Commands(service, (session) => {
      const summary = this.#sessions.get(session)?.record?.summary;
      if (summary !== undefined)
        this.#send?.({ type: "session_updated", session: this.#meta(summary) });
    });
  }

  #known(session: string): Known {
    const found = this.#sessions.get(session);
    if (found !== undefined) return found;
    const fresh: Known = {
      position: 0,
      projection: new Projection(),
      pending: Promise.resolve(),
      control: Promise.resolve(),
      hold: 0,
      savedEdits: new Set(),
      refusedSteers: new Set(),
      notices: new Map(),
      added: new Set(),
      record: undefined,
      owed: 0,
      paid: 0,
      settling: false,
      cleared: 0,
      awaiting: new Map(),
      echoed: new Set(),
      unseen: new Set(),
      drafts: NO_DRAFTS,
      saving: new Map(),
      context: {},
      reported: false,
      options: undefined,
      told: undefined,
    };
    this.#sessions.set(session, fresh);
    return fresh;
  }

  // Snapshot, live tail and command confirmations share one cursor per session.
  #serial<T>(session: string, run: () => Promise<T>): Promise<T> {
    if (!newSession(session)) throw new Error("Invalid new session.");
    const known = this.#known(session);
    const result = known.pending.then(run);
    known.pending = result.then(
      () => {},
      () => {},
    );
    return result;
  }

  // A completed socket write is recorded as unknown pending the worker
  // report. Give only a dispatch we actually saw a bounded sending label.
  // Never change the record, the queue, or what an operator can retry.
  #observeDispatch(known: Known, page: T_RecordPage): void {
    const { session } = page.summary;
    const previous = new Set(known.record?.items.filter(item =>
      queued(item) || item.state.tag === "sending").map(item => item.prompt));
    for (const { prompt, state } of page.items) {
      if (state.tag !== "unknown" || state.link !== "/sessions/" + session) {
        known.awaiting.delete(prompt);
        continue;
      }
      if (known.awaiting.get(prompt) === state.attempt_id) continue;
      if (!previous.has(prompt) && known.awaiting.get(prompt) !== "") {
        known.awaiting.delete(prompt);
        continue;
      }
      known.awaiting.set(prompt, state.attempt_id);
      const generation = this.#generation;
      setTimeout(() => {
        if (known.awaiting.get(prompt) !== state.attempt_id) return;
        known.awaiting.delete(prompt);
        if (generation === this.#generation && this.#sessions.get(session) === known && known.record)
          this.#send?.({ type: "session_updated", session: this.#meta(this.#actions.row(session) ?? known.record.summary) });
      }, this.sendingMs);
    }
  }

  #wait(reason: string): string {
    const prefix = "Waiting for a free start place. Occupied by ";
    if (!reason.startsWith(prefix)) return reason;
    return prefix + reason.slice(prefix.length).split(", ").map(id => this.#titles.get(id) || id).join(", ");
  }

  /** The messages of a session and what became of them. The answers stay out
   *  unless `replies` asks: the conversation has them. A delivered message never
   *  changes again, so a page of these is read once. */
  async #history(session: string, replies = false, fresh = false, cancel?: AbortSignal): Promise<T_RecordPage> {
    for (;;) {
      const known = this.#known(session);
      const floor = Math.max(known.shown?.order ?? 0, known.record?.summary.order ?? 0);
      const read = await this.#messages(session, replies, fresh, cancel);
      const order = read.summary.order ?? Infinity;
      // Asked for after all that is known here, and still older: the service
      // counts anew, and what was known does not compare with it.
      if (fresh && order < floor) {
        delete known.shown;
        known.record = undefined;
      }
      if (replies) return older(read.summary, known.record?.summary) ? read : this.#recorded(session, read);
      const newest = this.#recorded(session, read);
      if (!older(newest.summary, known.shown)) return newest;
      // The list has shown a newer state meanwhile.
      fresh = true;
    }
  }
  async #messages(session: string, replies: boolean, fresh: boolean, cancel?: AbortSignal): Promise<T_RecordPage> {
    const before = replies ? undefined : this.#known(session).finished;
    let after = before?.after;
    const items: T_Entry[] = [...before?.items ?? []];
    let finished = true;
    let order: T_Summary["order"];
    for (;;) {
      const answer = await this.#service.command({
        tag: "history",
        session,
        ...(after === undefined ? {} : { after }),
      }, undefined, !replies, fresh, cancel);
      if (
        answer.tag !== "ok" ||
        answer.response.tag !== "record" ||
        answer.response.summary.session !== session
      )
        throw new Error("Session history is unavailable.");
      const page = answer.response;
      if (!after && !page.next) return page;
      items.push(...page.items);
      // The whole is only as new as its oldest page.
      const { order: at } = page.summary;
      order = at === undefined || order === undefined || at < order ? at : order;
      if (page.next === undefined)
        return { ...page, items, summary: order === undefined ? page.summary : { ...page.summary, order } };
      if (page.next.position <= (after?.position ?? 0)) throw new Error("Invalid history cursor.");
      after = page.next;
      finished &&= page.items.every((item) => item.state.tag === "delivered");
      if (finished && !replies) this.#known(session).finished = { after, items: [...items] };
    }
  }

  /** The newest record of all. Answers overtake each other on a slow line. */
  #recorded(session: string, complete: T_RecordPage): T_RecordPage {
    const known = this.#known(session);
    if (known.record && older(complete.summary, known.record.summary)) return known.record;
    this.#observeDispatch(known, complete);
    known.record = complete;
    for (const steer of complete.items.flatMap((item) => item.steers ?? []))
      if (steer.from_session !== undefined) known.added.add(steer.operation);
    for (const item of complete.items)
      if (item.origin !== undefined || item.from_session !== undefined) known.notices.set(item.prompt, item);
    return complete;
  }

  // Older Stop commands held the queue independently of Pause drain.
  // Opening a session must never release that hold.
  #stopHold(session: string): boolean {
    const record = this.#sessions.get(session)?.record;
    return this.#actions.queueControl && record?.summary.activity === "idle" &&
      Boolean(record.stopped_queue?.prompts.length);
  }

  loginOwner: () => unknown = () => undefined;
  /** The ledger of the page. An answer of another one never gets here. */
  origin?: () => string | undefined;
  #here(): string | undefined { return (this.origin ?? this.ledger)?.(); }
  /** A row read together with the holds. The page says when it shows them. */
  #read(history: T_RecordPage): Json {
    const known = this.#known(history.summary.session);
    if (known.shown && older(history.summary, known.shown)) return this.#meta(known.shown);
    known.shown = history.summary;
    return { ...this.#meta(history.summary), ...(history.pause_mark ? { matrix_hold: history.pause_mark } : {}) };
  }
  /** What a read found is not yet what the person sees. */
  #seen(session: string, record: T_RecordPage): T_RecordPage {
    if (!this.#presses || !record.pause_mark) return record;
    const { pause_mark: _hidden, ...shown } = record;
    const seen = this.#presses.seen(session);
    return seen ? { ...shown, pause_mark: seen as typeof record.pause_mark } : shown;
  }
  /** Resume lets go of what the person sees. If the page has shown no hold of
   *  this session yet, it shows the present state first and nothing is sent. */
  async #unseen(session: string, record: T_RecordPage): Promise<Changed | undefined> {
    if (!record.pause_mark || !this.#presses || this.#presses.seen(session)) return;
    await this.changed(session).catch(() => undefined);
    if (!this.#presses.seen(session)) return { state: "refused", reason: LATER };
    return { state: "refused", reason: "This is the present state of the session. Check it, then press Resume again." };
  }
  #meta(summary: T_Summary): Json {
    const prior = this.#actions.row(summary.session)?.worker;
    if (prior?.state !== summary.worker?.state || prior?.attempt_id !== summary.worker?.attempt_id) {
      this.refreshMachines?.();
      if (prior?.attempt_id !== summary.worker?.attempt_id && this.#activity.delete(summary.session)) {
        if (this.#send) this.expireTasks(summary.session);
      }
    }
    if (this.#send) this.#review(summary, this.#send);
    this.#titles.set(summary.session, summary.title);
    const { approvals, questions, context, start } = summary;
    const read = this.#sessions.get(summary.session)?.context;
    const usage = read?.usage ?? context;
    const commands = this.#commands.show(summary, this.#opened.has(summary.session));
    const call = this.#children.observe(summary) ? summary.call : undefined;
    // A worker which has ended rests like one of the old page. Only a message
    // which waits for it, or a dead worker which still holds its place, asks
    // for a person.
    const rests =
      summary.again === "offered" &&
      !summary.holds?.length &&
      (summary.worker === undefined || summary.worker.state === "ended");
    const reload =
      summary.again === "offered" && !summary.holds?.length && (!rests || summary.queued > 0);
    const needsPerson = call?.state === "unclear" || call?.state === "needs_person";
    const { id: machine, name: label } = this.#placed(summary);
    const title: string = summary.title.length > 0 ? summary.title : summary.session;
    let named: string | undefined;
    const known = this.#sessions.get(summary.session);
    // An ordinary choice between turns needs no action until a prompt
    // actually waits for it. Keep missing modes and overdue changes visible.
    const confirming = summary.issue?.input_id === "options" &&
      summary.issue.state === "waiting" &&
      summary.issue.reason === "Waiting for the worker to confirm model and effort before the next prompt.";
    const sending = (item: T_Entry) => item.state.tag === "unknown" &&
      known?.awaiting.get(item.prompt) === item.state.attempt_id &&
      (!summary.issue || confirming) && !summary.holds?.length && summary.start.tag === "ready" &&
      !summary.worker?.reason && !summary.again;
    const reasons = new Set(
      known?.record?.items.flatMap(item => sending(item) ? [] : waitingReason(item)),
    );
    if (call !== undefined) {
      named = title + (call.preset ? " · " + call.preset : "");
      if (needsPerson)
        reasons.add(
          call.state === "unclear"
            ? "Call outcome unclear. A person must look."
            : "Call needs a person.",
        );
      if ((call.notice === "owed" || call.notice === "queued") && call.notice_reason)
        reasons.add("Call notice pending. " + call.notice_reason);
      if (call.notice === "dropped") reasons.add("Call notice was not sent.");
    }
    for (const item of this.#sessions.get(summary.session)?.record?.items ?? [])
      for (const steer of item.steers ?? []) {
        if (steer.state === "taken") continue;
        if (steer.state === "waiting" || steer.state === "sending") {
          reasons.add("Wait for this Steer to finish before steering again.");
          continue;
        }
        reasons.add(
          "Steer · " +
            (steer.state === "unclear" ? "unknown" : steer.state.replaceAll("_", " ")) +
            (steer.reason !== undefined ? " · " + steer.reason : "") +
            " · " +
            steer.text,
        );
      }
    // As in the old page, only a prompt waits for the Machine. No notice follows
    // when it has proved its network, so an idle session would keep the text.
    const floor = summary.issue?.input_id === "floor" ? summary.issue.reason : undefined;
    if (summary.issue !== undefined && ((!confirming && floor === undefined) || summary.queued > 0)) {
      const last = this.#sessions
        .get(summary.session)
        ?.record?.items.findLast((item) => !queued(item));
      // A choice cannot reach the worker behind a prompt of which nobody knows the end.
      reasons.add(
        summary.issue.input_id === "options" && last !== undefined && unclear(last) && !sending(last)
          ? "The last prompt has an unknown outcome. End and resume the session to go on."
          : summary.issue.reason,
      );
    }
    if (summary.holds?.length || summary.again === "held")
      reasons.add("Account on hold. Check the account before retrying.");
    // The page adds what to do.
    else if (reload) reasons.add("The agent stopped");
    const recovery = this.#reload && launchAction(summary);
    if (recovery) reasons.add("Choose Reload to review " + recovery + ".");
    // A start under way is progress. The page says so itself, beside a spinner.
    else if (start.tag !== "ready" && start.tag !== "starting") reasons.add(start.reason ?? "Start unconfirmed.");
    if (summary.worker?.reason !== undefined) reasons.add(summary.worker.reason);
    // Only alone is it no warning about the account.
    const network = NETWORK_WAIT.get(floor ?? "");
    const waits = network !== undefined && reasons.delete(floor ?? "");
    const transient = waits && reasons.size === 0;
    if (waits) reasons.add(network);
    const step = waitStep(summary, reasons);
    return {
      ...this.#actions.show(summary),
      ...this.#service.questions.metadata(summary.session),
      ...(this.#folders.detached(summary.session) ? { sidebar_detached: true } : {}),
      ...queueOffer(this.#sessions.get(summary.session)?.record),
      ...commands,
      ...this.#actions.conversation(summary, commands["next_commands"]),
      id: summary.session,
      ...(this.#here() ? { matrix_ledger: this.#here() } : {}),
      provider: summary.provider,
      ...updateMeta(this.#updates ? summary.update : undefined,this.#automatic && summary.automatic?.enabled===true),
      ...(summary.login_scope === undefined ? {} : {
        provider_account_id: "bound-" + accountOf(this.#choice, summary.login_scope), owner_user_id: this.loginOwner(),
      }),
      machine_id: machine ?? "local",
      ...(machine === undefined || label === machine ? {} : { machine_name: label }),
      cwd: summary.worktree ?? summary.project ?? "",
      workspace_name: summary.project ?? summary.provider,
      ...(summary.project === undefined ? {} : { workspace_id: summary.project }),
      ...this.#locations.get(summary.session),
      title,
      next_reviewer: summary.review_model ?? known?.record?.summary.review_model,
      ...(call === undefined
        ? summary.call === undefined && summary.parent !== undefined && summary.parent !== summary.session
          ? { parent_session_id: summary.parent, parent_relation: "delegation" }
          : {}
        : {
            parent_session_id: summary.parent,
            parent_relation: "spawned",
            next_title: named,
          }),
      created_at_ms: summary.created_ms,
      ...(summary.muted === true ? { next_muted: true } : {}),
      ...(summary.paused === true || this.#stopHold(summary.session) ? { paused: true } : {}),
      ...this.#trash.show(summary, title),
      status: rests ? "exited" : status(summary),
      origin: "web",
      ...(summary.automation === undefined ? {} : {
        title: summary.automation + " · " + title,
        trigger: { kind: "automation", source: summary.automation, correlation_key: summary.session, outcome: approvals + questions > 0 ? "needs_approval"
            : summary.automation_state === "completed" ? "resolved"
            : summary.automation_state === "unknown" ? "escalated"
            : summary.automation_state === "running" || summary.automation_state === "starting" ? "running" : "failed" },
      }),
      ...(needsPerson
        ? { attention: { approvals, questions, other: 1 } }
        : approvals + questions === 0
          ? {}
          : { attention: { approvals, questions } }),
      ...(queuedEnd(summary) || summary.issue?.input_id?.startsWith("worker:check:") ? { next_delivery_check: true }
        : (reload || recovery || deliveryAttempt(summary)) && !summary.holds?.length ? { resource_wait_action: "reload" } : {}),
      ...(step ? { next_wait_step: step } : {}),
      ...(transient || (step && reasons.size) ? { resource_wait_kind: "transient" } : {}),
      ...(reasons.size === 0 ? {} : { resource_wait: [...new Set([...reasons].map(reason => this.#wait(reason)))].join(deliveryAttempt(summary) ? " · " : "\n") }),
      ...(usage === undefined
        ? {}
        : {
            context_used: context?.used ?? usage["used"],
            context_size: context?.size ?? usage["size"],
          }),
      ...(usage === undefined || (context?.observed_at_ms === undefined && read?.usage === undefined && read?.compacted === undefined)
        ? {}
        : {
            usage: {
              raw: null,
              observed_at_ms: 0,
              ...usage,
              ...(read?.compacted === undefined ? {} : { compacted_at_ms: read.compacted }),
            },
          }),
    };
  }

  /** The row of a list, or what is known of a later time. */
  #newest(row: T_Summary): T_Summary {
    const known = this.#known(row.session);
    if (known.shown && older(row, known.shown)) return known.shown;
    return known.shown = row;
  }

  // Missing rows cause the GUI to prune drafts. Publish only a complete listing.
  async #listing(preview?: (rows:readonly T_Summary[]) => void): Promise<T_Summary[]> {
    const rows = new Map<string, T_Summary>();
    // The pages mostly begin where they began before. Asked for together they
    // take one wait. The cursors that come back still decide what counts.
    const guessed = this.listPages.read();
    const asked = new Map<number, Promise<Answer>>();
    const ask = (position: number): Promise<Answer> => {
      const known = asked.get(position);
      if (known !== undefined) return known;
      const answer = this.#service.command(listPage(position));
      asked.set(position, answer);
      return answer;
    };
    const begins: number[] = [];
    let position = 0;
    for (;;) {
      begins.push(position);
      const current = ask(position);
      const at = position;
      for (const next of guessed.filter((n) => n > at).slice(0, AT_ONCE - 1)) void ask(next);
      const result = await current;
      if (result.tag !== "ok" || result.response.tag !== "listing")
        throw new Error("Session list unavailable.");
      for (const row of result.response.sessions) {
        if (!newSession(row.session) || rows.has(row.session))
          throw new Error("Invalid session list.");
        rows.set(row.session, row);
      }
      const next = result.response.next;
      if (position === 0 && next && result.response.sessions.length <= 12) preview?.(result.response.sessions);
      if (next === undefined) {
        if (JSON.stringify(begins.slice(1)) !== JSON.stringify(guessed)) this.listPages.write(begins.slice(1));
        return [...rows.values()];
      }
      if (next.position <= position) throw new Error("Invalid list cursor.");
      position = next.position;
    }
  }

  /** Where the pages of the list began last time. */
  listPages: Pages = new Pages();

  /** Asks for the list and the folders before the line that needs them is up. */
  early(call: Call, before?: Service): void {
    this.#early = true;
    if (before) this.#service.adopt(before);
    for (const position of [0, ...this.listPages.read()].slice(0, AT_ONCE))
      this.#service.earlyList(position, call);
    this.#service.earlyFolders(call);
  }
  #early = false;

  earlyFolders(): void {
    this.#service.earlyFolders();
  }

  /** The same for the conversation the page is about to open. */
  earlyConversation(session: string, call?: Call, cancel?: AbortSignal): void {
    if (this.#hidden || this.#deleted.has(session) || !newSession(session)) return;
    this.#service.early("/v1/commands", { tag: "history", session }, true, call, cancel);
    if (!this.#service.expects(session)) {
      // Before the offers arrive there is no throughput estimate yet.
      const limit = !cancel && this.#service.adaptive ? this.#service.tail(session) : 32;
      this.#service.early("/v1/transcript", {session, limit}, false, call, cancel);
    }
  }

  async #drafts({ session, drafts: changes }: T_Summary, opening = false): Promise<readonly Json[]> {
    const known = this.#known(session);
    if (changes === undefined) known.drafts = NO_DRAFTS;
    else if (changes !== known.drafts.changes || (opening && known.drafts.incomplete.size > 0)) {
      const items: T_Draft[] = [];
      let after: T_PageCursor | undefined;
      do {
        const answer = await this.#service.command({
          tag: "drafts",
          ...(this.#actions.draftOrder ? { expected: changes } : {}),
          session,
          ...(after === undefined ? {} : { after }),
        });
        if (this.#actions.draftOrder && answer.tag === "refused")
          throw new DraftRevisionChanged("Drafts changed while reading the queue.");
        if (
          answer.tag !== "ok" ||
          answer.response.tag !== "drafts" ||
          answer.response.session !== session
        )
          throw new Error("Drafts are unavailable.");
        items.push(...answer.response.items);
        const next = answer.response.next;
        if (next !== undefined && next.position <= (after?.position ?? 0))
          throw new Error("Invalid drafts cursor.");
        after = next;
      } while (after !== undefined);
      const incomplete = new Set<string>();
      const rows = await Promise.all(
        items.map(async ({ id, revision, text, content, schedule }) => {
          const preview = await previews(this.#service, session, content);
          if (preview.unavailable) incomplete.add(id);
          return {
            ...(schedule === undefined ? {} : { schedule }),
            id,
            cmid: id,
            revision,
            text,
            content: preview.content,
          };
        }),
      );
      known.drafts = { changes, items, rows, incomplete };
    }
    return known.drafts.rows;
  }

  paid?: PaidReturns;
  stopMissing?: () => void;
  watchPaid(current: () => string | undefined, notice: (text: string) => void): void {
    this.stopMissing?.();
    this.stopMissing = watchMissingWorker(this.#service, current, s => this.#actions.row(s), s => this.changed(s), notice);
    this.paid = new PaidReturns(current, async (session, item, send, valid) => {
      try {
        const result = await decide(this.#service, session, item, send, valid);
        if (current() === session) notice(result);
        await this.changed(session);
      } catch { if (current() === session) notice("Check the conversation and Drafts before continuing."); }
    });
  }

  async #queue(record: T_RecordPage, confirmed: readonly string[], opening = false, cancel?: AbortSignal): Promise<Json> {
    // A steer can reserve or return the draft between the two reads.
    // Refresh both once without dropping the receipt line or replaying a write.
    let drafts: readonly Json[];
    try {
      drafts = await this.#drafts(record.summary, opening);
    } catch (error) {
      if (!(error instanceof DraftRevisionChanged)) throw error;
      record = await this.#history(record.summary.session);
      drafts = await this.#drafts(record.summary, opening);
    }
    this.paid?.update(record.summary.session, record.items.filter(paidReturn));
    const { savedEdits: saved, refusedSteers } = this.#known(record.summary.session);
    // Recovery IDs preserve the original operation. Service evidence takes
    // precedence over local refusals and works after reload on any device.
    const steers = drafts.some(d => String(d["id"]).startsWith("recovery-"))
      ? new Map(record.items.flatMap(item => item.steers ?? []).map(s => [String(s.operation), s])) : undefined;
    const explained = drafts.map(draft => {
      const id = draft["id"];
      if (typeof id !== "string" || !id.startsWith("recovery-")) return draft;
      const operation = id.slice("recovery-".length);
      const steer = steers?.get(operation);
      const refused = steer ? steer.state === "not_delivered" && steer.text === draft["text"] : refusedSteers.has(operation);
      return refused ? { ...draft, refusedSteer: operation } : draft;
    });
    this.#version += 1;
    const patch = {
      type: "sync_patch",
      state: `queue:${record.summary.session}`,
      version: this.#version,
      value: {
        ...(this.#submissions.get(record.summary.session)?.operations.size ? {saving:true} : {}),
        ...(this.#leases ? editFields(record.queue?.editing) : {}),
        queue: await Promise.all(
          inOrder(record.items.filter(queued), record).map((item) => row(item, this.#service, record.summary.session)),
        ),
        drafts: [
          ...(await Promise.all(record.items.filter(kept).map((item) => row(item, this.#service, record.summary.session)))),
          ...explained,
        ],
      },
      confirmed: saved.size ? [...confirmed, ...saved] : confirmed,
    };
    // Drain only after all reads succeeded. A lease update may be the first
    // complete snapshot after a saved edit lost its history response.
    // A switched-away bootstrap never reaches the page.
    cancel?.throwIfAborted();
    saved.clear();
    return patch;
  }

  #contexts(rows: readonly T_Summary[], send?: Send): void {
    const value = Object.fromEntries(rows.flatMap(row => row.handoff_version ? [[`session_context:${row.session}`, row.handoff_version]] : []));
    if (Object.keys(value).length) send?.({type:"sync_patch",state:"preferences",version:++this.#version,value,confirmed:[],resync:true});
  }
  readable?: () => void;
  /** `shelf` are the sessions this device knew before. */
  async connect(send: Send, offers?: unknown, shelf: readonly string[] = [], preview?: Send, watched?: Promise<void>): Promise<void> {
    this.#opening = undefined;
    const generation = ++this.#generation;
    this.#closed = false;
    // Only upserts until the entire directory is known. A partial sessions
    // message would retire local drafts belonging to later pages.
    let first: readonly T_Summary[] | undefined;
    let ready = false;
    const show = () => {
      if (!preview || !ready || generation !== this.#generation || !first) return;
      for (const row of first) {
        if (this.#deleted.has(row.session)) continue;
        preview({type:"session_updated", session:this.#meta(row)});
        // The row names its model from these.
        if ("options" in row) preview({type:"config_options", session_id:row.session, options:this.#actions.shown(row.session,row.options)});
      }
    };
    // A conversation needs the verified identity and offers. Only the list
    // has to start after the watch so no intervening change is missed.
    const list = () => this.#listing(rows => { first = rows; show(); });
    const listing = watched ? watched.then(list) : list();
    listing.catch(() => undefined);
    const offered = await offers;
    if (generation !== this.#generation) return;
    this.#service.configure(offered);
    this.#leases?.close();
    this.#leases = record(offered) && offered["queue_lease"] === true ? new QueueLeases(this.#service) : undefined;
    this.#steerSource = record(offered) && offered["steer_source"] === true;
    this.#locations.clear();
    this.#service.questions.reset(record(offered) && offered["side_questions"] === true, (id) => this.isCodex(id));
    this.#actions.reset(offered);
    this.#list.reset(offered);
    this.#observeChildren = record(offered) && offered["worker_subagents"] === true;
    this.#branches = record(offered) && offered["conversation_branches"] === true;
    this.#reload = typeof offered === "object" && offered !== null && "session_reload" in offered && offered.session_reload === true;
    this.#updates=typeof offered === "object" && offered !== null && "session_provider_update" in offered && offered.session_provider_update===true;
    this.#automatic=this.#updates && record(offered) && offered["automatic_updates"]===true;
    this.#choice = offered;
    this.#places = places(offered);
    this.#homes = homes(offered);
    this.#deletes = record(offered) && (offered["delete_permanently"] === true || offered["empty_trash"] === true);
    this.#trash.deletes = this.#deletes;
    this.#trash.empty = record(offered) && offered["empty_trash"] === true;
    this.#library = record(offered) && offered["draft_library"] === true;
    ready = true;
    this.readable?.();
    show();
    const [listed, arranged] = await Promise.all([listing, this.#folders.open(offered)]);
    if (generation !== this.#generation) return;
    const lost = await this.#lost(shelf, listed);
    if (generation !== this.#generation) return;
    const rows = listed.filter(row => !this.#deleted.has(row.session)).map(row => this.#newest(row));
    // First, so that the list does not count them as a failed read.
    for (const { session } of lost) send({ type: "session_removed", session_id: session });
    this.#titles.clear();
    for (const row of rows) this.#titles.set(row.session,row.title);
    this.#trash.learn(rows);
    send({ type: "sessions", sessions: rows.map((row) => this.#meta(row)) });
    this.#contexts(rows, send);
    send({ type: "sync_patch", state: "title", version: 1, value: {}, confirmed: [], resync: true });
    for (const patch of arranged) send(patch);
    for (const row of rows) this.#review(row, send);
    this.#checkOpening(rows);
    this.#send = send;
    for (const known of this.#sessions.values()) known.told = undefined;
    this.#models(rows);
    this.#activity.clear();
    this.#machineRows = undefined;
    this.offer(offered);
    send({ type: "bootstrap_complete" });
    // An answer from before the watch may miss a change that no notice names.
    this.behind = this.#early;
    this.#early = false;
    // What the line before this one could not read. The page mostly asks for
    // the conversation anew by itself, which brings the same.
    const here = new Set<string>(rows.map((row) => row.session));
    for (const [session, known] of this.#sessions) {
      if (!here.has(session)) known.paid = known.owed;
      else if (!this.behind && this.#opened.has(session) && (known.shown?.last ?? 0) > known.position) known.owed++;
      this.#settle(session, 1500);
    }
  }
  #checkOpening(rows: readonly T_Summary[]): void {
    // If the directory already saw a newer position, start its tail
    // beside history as usual, without waiting for the second check.
    const opening = this.#opening;
    if (opening && !rows.some(row => row.session === opening.session && row.last === opening.page.last))
      this.#opening = undefined;
  }
  /** Whether the list has to be read once more behind a line that is up. */
  behind = false;
  /** Only a deletion that the service confirms takes a session away. */
  async #lost(before: readonly string[], rows: readonly T_Summary[]): Promise<T_GoneItem[]> {
    if (!this.#deletes) return [];
    const present = new Set<string>(rows.map((row) => row.session));
    const missing = before.filter((id) => !present.has(id) && newSession(id));
    const found = await gone(this.#service, missing);
    for (const item of found) this.#deleted.set(item.session, item);
    return found;
  }
  #removed(items: readonly T_GoneItem[]): void {
    if (items.length) this.refreshMachines?.();
    for (const item of items) {
      this.#titles.delete(item.session);
      this.#activity.delete(item.session);
      clearTimeout(this.#taskTimers.get(item.session));
      this.#taskTimers.delete(item.session);
      this.#deleted.set(item.session, item);
      this.#actions.forget(item.session);
      this.#trash.forget(item.session);
      forgetTail(item.session);
      this.#sessions.delete(item.session);
      if (this.#back?.session === item.session) this.#back = undefined;
      this.#deferredSessions.delete(item.session);
      if (this.#growing?.session === item.session) this.#cut(false);
      this.#opened.delete(item.session);
      this.#send?.({ type: "session_removed", session_id: item.session });
    }
  }
  purge(body: unknown): Promise<Response> {
    if (!this.#deletes)
      return Promise.resolve(
        Response.json({ error: "Deleting permanently is not available here. Nothing was deleted." }, { status: 409 }),
      );
    return purge(this.#service, body, {
      library: this.#library,
      view: this.#trash,
      title: (session) => this.#actions.row(session)?.title || session,
      removed: (items) => this.#removed(items),
      refreshFolders: (plan) => { this.#folders.erased(plan); return this.#folders.read(); },
      again: (sessions) => {
        for (const session of sessions) void this.changed(session).catch(() => undefined);
      },
    });
  }
  trashWaits(dataset: unknown): Promise<Response | undefined> {
    if (!this.#deletes) return Promise.resolve(undefined);
    return waits(this.#service, dataset);
  }
  trashKeepFor(body: Json, dataset: unknown): Promise<Response | undefined> {
    if (!this.#deletes) return Promise.resolve(undefined);
    return keepFor(this.#service, body, dataset);
  }

  /** The Machines and projects a new session can have, whenever they are read. */
  offer(offers: unknown): void {
    this.#machineOffer = record(offers) && offers["settings_machines"] === true ? offers : undefined;
    this.#choice = offers;
    this.#places = places(offers);
    this.#homes = homes(offers);
    this.#revision += 1;
    // Project and extension reads carry no capacity. Only a new Machine
    // snapshot, a withdrawn offer or a new connection replaces this one.
    if (!record(offers) || offers["settings_machines"] !== true) this.#machineRows = undefined;
    else if ("machine_rows" in offers) this.#machineRows = offers["machine_rows"];
    const current = record(offers) ? { ...offers, machine_rows: this.#machineRows } : offers;
    this.#send?.(inventory(current, this.#revision));
  }
  capacity(rows: unknown): void {
    if (!this.#machineOffer || JSON.stringify(this.#machineRows) === JSON.stringify(rows)) return;
    this.#machineRows = rows;
    this.#send?.(inventory({ ...this.#machineOffer, machine_rows: rows }, ++this.#revision));
  }
  followFile(session: string, href: string): boolean {
    const row = this.#actions.row(session);
    const link = fileLink(session, row?.folder ?? "", href, row?.worktree);
    if (!link) return false;
    if (!row?.tree) this.#error(session, "Files are unavailable for this session.");
    else if (link === "outside") this.#error(session, "This file is not in the checkout of this session.");
    else {
      const patch = this.review.reveal(session,link.path,link.line);
      if (patch) this.#send?.(patch);
    }
    return true;
  }

  reviewOffer(session: string, name: string): boolean {
    const row = this.#actions.row(session);
    if (!row?.repository) return false;
    if (name === "selection") return this.#actions.selection.has(this.#places.get(row.project ?? "") ?? "") &&
      row.provider === "codex" && !!row.worktree && this.#actions.explain;
    return (name === "worktrees" && !!row.worktree) ||
      (name === "pulls" && row.pulls === true && row.extensions === true) ||
      (name === "explain" && this.#actions.explain);
  }
  sessionProvider(session: string): string | undefined {
    return this.#actions.row(session)?.provider;
  }
  isCodex(session: string): boolean {
    return this.sessionProvider(session) === "codex";
  }
  // The activity reader resolves a Machine through service_projects. An
  // available worker alone cannot establish that binding or ownership.
  readonly #activity = new Map<string, { attempt: string; delay: number; until: number; pending: boolean }>();
  activityRead(session: string, call: Call): Call {
    const attempt = this.#actions.row(session)?.worker?.attempt_id;
    const generation = this.#generation;
    return async (path, init) => {
      if (path !== "/v1/activity") return call(path, init);
      if (!attempt || generation !== this.#generation ||
          this.#actions.row(session)?.worker?.attempt_id !== attempt) return new Response(null, { status: 409 });
      const prior = this.#activity.get(session);
      const poll = prior?.attempt === attempt ? prior : { attempt, delay: 0, until: 0, pending: false };
      if (poll.pending || poll.until > performance.now()) return new Response(null, { status: 409 });
      this.#activity.set(session, poll);
      poll.pending = true;
      let response: Response | undefined;
      try {
        response = await call(path, init);
        return response;
      } finally {
        poll.pending = false;
        if (response?.status === 403) poll.until = Infinity;
        else if (response && response.status < 500 && response.status !== 429) poll.until = poll.delay = 0;
        else if (!init.signal?.aborted) {
          poll.delay = Math.min(60000, poll.delay * 2 || 4000);
          poll.until = performance.now() + poll.delay;
        }
      }
    };
  }
  hasWorker(session: string): boolean {
    const row = this.#actions.row(session);
    const poll = this.#activity.get(session);
    return row?.project !== undefined && row.start.tag === "ready" &&
      (row.worker?.state === "available" || (row.worker?.state === "ending" && queuedEnd(row))) &&
      !(poll?.attempt === row.worker.attempt_id && poll.until === Infinity);
  }
  reviewSessions(): readonly T_Summary[] {
    return this.#actions.rows;
  }
  /** The Machine of its project, or of its account when it has none. */
  #machine({ project, login_scope, fork_account }: T_Summary): string | undefined {
    return this.#places.get(project ?? "") ?? this.#homes.get(login_scope ?? fork_account ?? "");
  }
  #placed(summary: T_Summary): Placed {
    const id = this.#machine(summary);
    const account = summary.login_scope;
    return {
      id,
      name: id === undefined ? undefined : machineName(this.#choice, id),
      account: account === undefined ? undefined : accountOf(this.#choice, account),
    };
  }
  providers(): Drawn[] {
    return this.#actions.rows.map(({ provider, update }) =>
      this.#updates && update
        ? { provider, version: update.current, digest: update.source }
        : { provider },
    );
  }
  told(): Told[] {
    return this.#actions.told();
  }

  readonly #taskTimers = new Map<string, ReturnType<typeof setTimeout>>();
  // One invalidation per read. Only a mounted task reader requests another list.
  expireTasks(session: string): void {
    clearTimeout(this.#taskTimers.get(session));
    this.#taskTimers.delete(session);
    const poll = this.#activity.get(session);
    const until = poll && poll.attempt === this.#actions.row(session)?.worker?.attempt_id ? poll.until : 0;
    if (until === Infinity) return;
    // Repeated reads from other panels must not postpone a scheduled retry.
    const wait = until > 0 && !poll?.pending ? Math.max(1, Math.ceil(until - performance.now())) : 4000;
    this.#taskTimers.set(session, setTimeout(() => {
      this.#taskTimers.delete(session);
      this.#send?.({ type: "session_tasks_updated", session_id: session,
        controller_boot_epoch: "refresh", controller_watermark_seq: ++this.#version });
    }, wait));
  }

  close(): void {
    this.#closed = true;
    this.#cut();
    this.#opening = undefined;
    this.#service.forget();
    this.#leases?.close();
    this.#leases = undefined;
    this.#service.questions.reset(false);
    this.#actions.close();
    for (const timer of this.#taskTimers.values()) clearTimeout(timer);
    this.#taskTimers.clear();
    this.#activity.clear();
    this.refreshMachines = undefined;
    this.#submissions.clear();
    if (this.#uploads.size) {
      this.#uploads.clear();
      this.#uploadChanged();
    }
    for (const known of this.#sessions.values()) {
      known.awaiting.clear();
      known.unseen.clear();
    }
    this.#generation++;
    this.#send = undefined;
  }

  async *watch(signal: AbortSignal): AsyncGenerator<string | null> {
    let initial = true;
    for await (const notice of this.#service.watch(signal)) {
      if (signal.aborted) return;
      if (initial && notice !== null && notice !== "beat") throw new Error("Missing watch greeting.");
      yield notice === "beat" && initial ? null : notice;
      initial = false;
    }
  }

  /** What a notice of the watch asks for: one session, or the list. */
  async follow(notice: string | null, signal: AbortSignal): Promise<void> {
    if (notice === null) await this.refresh(signal);
    else if (newSession(notice)) {
      // The page sounds a permission only while hidden. Keep each opened
      // conversation on its ordinary ordered stream (or notice fallback).
      if (this.#hidden && this.#growing?.session !== notice &&
          !this.#opened.has(notice)) {
        this.#deferredSessions.add(notice);
        return;
      }
      const growing = this.#growing;
      // What the stream brings needs no question, as long as it does.
      if (growing?.session === notice) {
        if (this.#missing(growing) && growing.timer === undefined) this.#expect(growing);
        return;
      }
      this.#known(notice).owed++;
      try {
        await this.changed(notice);
      } catch (error) {
        // The line begins anew after this. If not, the debt is still paid.
        this.#settle(notice, this.pauseMs);
        throw error;
      }
      this.#grow(notice);
    }
  }
  progress?: () => void;
  #closed = false;
  #hidden = false;
  readonly #deferredSessions = new Set<string>();

  visible(show: boolean): void {
    if (this.#hidden === !show || this.#closed) return;
    this.#hidden = !show;
    if (show) this.#resumeChanges();
  }

  // Bound the return burst even across repeated hide/show transitions.
  #resuming = 0;
  #resumeChanges(): void {
    for (const id of this.#deferredSessions) {
      if (this.#closed || this.#hidden || this.#resuming >= 4) return;
      this.#deferredSessions.delete(id);
      if (this.#deleted.has(id)) continue;
      this.#resuming++;
      this.#known(id).owed++;
      void this.changed(id).then(
        () => this.#grow(id),
        () => this.#settle(id, this.pauseMs),
      ).finally(() => {
        this.#resuming--;
        this.#resumeChanges();
      });
    }
  }
  /** The first of the growing pauses after a failed read, how long a stream may
   *  be silent after a notice, and how long none is opened after its end. */
  pauseMs = 500;
  quietMs = 4000;
  restMs = 5000;
  /** Called when reads fail again and again: the line may be a bad one. */
  broken: (() => void) | undefined;

  /** Reads until nothing is owed. A notice comes once, so what it is about must
   *  not depend on the luck of one answer. */
  #settle(session: string, first = 0): void {
    const known = this.#known(session);
    if (known.settling || known.paid >= known.owed) return;
    known.settling = true;
    void (async () => {
      for (let tries = 0, pause = first; ; pause = Math.min(8000, this.pauseMs * 2 ** tries++)) {
        if (pause > 0) await new Promise((resolve) => setTimeout(resolve, pause));
        if (this.#closed || this.#sessions.get(session) !== known || known.paid >= known.owed) return;
        await this.changed(session).catch(() => { if (tries === 4) this.broken?.(); });
        if (known.paid >= known.owed) return this.#grow(session);
      }
    })().finally(() => {
      known.settling = false;
      // Something new may be owed since the last look.
      if (!this.#closed && this.#sessions.get(session) === known) this.#settle(session);
    });
  }

  /** Whether a notice is about something the stream has not brought yet. */
  #missing(growing: Growing): boolean {
    return growing.covered <= (this.#service.noticed.get(growing.session) ?? Infinity);
  }
  /** Gives the stream some time for its next bytes. */
  #expect(growing: Growing, first = false): void {
    growing.waitingForFirst = first;
    clearTimeout(growing.timer);
    growing.timer = setTimeout(() => {
      if (this.#growing !== growing) return;
      this.#grewUntil = performance.now() + 6 * this.restMs;
      this.#cut();
    }, first && this.#service.adaptive ? 15000 : this.quietMs);
  }
  /** Ends the stream. What a notice still waits for is read instead. */
  #cut(owed = this.#growing?.timer !== undefined): void {
    const growing = this.#growing;
    if (growing === undefined) return;
    this.#growing = undefined;
    growing.end.abort();
    clearTimeout(growing.timer);
    if (!owed) return;
    this.#known(growing.session).owed++;
    this.#settle(growing.session);
  }

  /** The conversation a person looks at, and whether the service sends it. */
  looking: () => string | undefined = () => undefined;
  grows = false;
  #growing: Growing | undefined;
  #grewUntil = 0;

  select(session: string): void {
    if (this.#opening?.session !== session) this.#opening = undefined;
    if (this.#growing && this.#growing.session !== session) this.#cut();
    // A cached selection may never bootstrap again. open_session names
    // the new reader before the DOM used by looking() has caught up.
    this.#grow(session, true);
  }
  /** One conversation at a time comes as a stream, the one that is seen. A
   *  stream that ended by itself is not opened again at once. */
  #grow(session: string, selected = false): void {
    if (this.#closed || !this.grows || !this.#opened.has(session) || this.#growing?.session === session ||
        (!selected && this.looking() !== session) || performance.now() < this.#grewUntil) return;
    this.#cut();
    const end = new AbortController();
    const mine: Growing = { session, end, covered: 0 };
    this.#growing = mine;
    const generation = this.#generation;
    const here = () => this.#growing === mine && generation === this.#generation;
    const known = this.#known(session);
    const finished = known.finished;
    const version = known.record && this.#service.versions.get(known.record);
    if (version && known.record) mine.record = known.record;
    void (async () => {
      const heard = () => { if (mine.timer !== undefined && here()) this.#expect(mine, mine.waitingForFirst); };
      for await (const line of this.#service.follow(session, known.position, finished?.after.position, end.signal, heard, version))
        await this.#serial(session, async () => {
          if (here()) await this.#grown(mine, line, finished?.items ?? []);
        });
    })().catch(() => undefined).then(() => {
      if (!here()) return;
      this.#grewUntil = performance.now() + this.restMs;
      // A notice may have been left to the stream, or be on its way.
      this.#cut(true);
    });
  }
  async #grown(mine: Growing, line: T_Followed, before: readonly T_Entry[]): Promise<void> {
    const { session } = mine;
    const known = this.#known(session);
    const events = line.page.events.filter((event) => event.position > known.position);
    if (events.length > 0 && events[0]?.position !== known.position + 1) throw new Error("Frames are missing.");
    let history: T_RecordPage | undefined;
    if (line.record?.next === undefined && line.record !== undefined) {
      const record = { ...line.record, items: [...before, ...line.record.items] };
      history = this.#recorded(session, record);
      mine.record = record;
    } else if (line.record !== undefined || (line.order !== undefined && known.record !== mine.record))
      // Too long for a line. Or nothing is new for the stream, and the page
      // shows a state from elsewhere, which may be over by now.
      history = mine.record = await this.#history(session, false, true);
    const page = { ...line.page, events };
    await this.#noticeHistory(session, [page]);
    if (this.#deleted.has(session)) return;
    if (events.length > 0) this.#take(session, page, true);
    if (known.record) {
      const { summary } = known.record;
      const last = summary.last < line.page.last ? line.page.last : summary.last;
      // Without a record in the line this state is still the one of now.
      const same = known.record === mine.record;
      const order = same && line.order !== undefined && line.order > (summary.order ?? 0) ? line.order : summary.order;
      if (last !== summary.last || order !== summary.order) {
        known.record = { ...known.record, summary: { ...summary, last, ...(order === undefined ? {} : { order }) } };
        if (same) mine.record = known.record;
        if (history !== undefined) history = known.record;
      }
    }
    if (history !== undefined) await this.#tellChange(session, history);
    if (line.order !== undefined) {
      mine.covered = line.order;
      if (this.#growing === mine && ((mine.waitingForFirst && !this.#service.noticed.has(session)) || !this.#missing(mine))) {
        clearTimeout(mine.timer);
        delete mine.timer;
      }
    }
    this.#arrived(session);
  }
  /** Who waits for the stream to bring a state. */
  readonly #sight = new Map<string, () => void>();
  #arrived(session: string): void {
    this.#sight.get(session)?.();
  }
  /** The state that has this message, if the stream has brought it or is about
   *  to: the service sends it when it takes the message. */
  #streamed(session: string, operation: string): Promise<T_RecordPage | undefined> {
    return this.#brought(session, (record) => record.items.some((item) => item.prompt === operation));
  }
  async #brought(session: string, wanted: (record: T_RecordPage) => boolean): Promise<T_RecordPage | undefined> {
    const has = () => {
      const record = this.#growing?.session === session ? this.#known(session).record : undefined;
      return record !== undefined && wanted(record) ? record : undefined;
    };
    if (this.#growing?.session !== session || has()) return has();
    await new Promise<void>((resolve) => {
      const done = () => {
        clearTimeout(timer);
        this.#sight.delete(session);
        resolve();
      };
      const timer = setTimeout(done, 400);
      this.#sight.set(session, () => { if (has()) done(); });
    });
    return has();
  }
  /** Whether a person looks at this session, so that it is read first. */
  opened(session: string): boolean {
    return this.#opened.has(session);
  }

  #refreshing: Promise<void> | undefined;
  /** The list of now, and what is new in the conversations that are open.
   *  `listed` runs once the page has the list. The conversations can take
   *  much longer, and whether the service answers is known without them. */
  async refresh(signal: AbortSignal, listed?: () => void): Promise<void> {
    // A probe can share a refresh. A notice can name a change made after
    // the request left, so it needs a check after the one in progress.
    while (this.#refreshing) {
      await this.#refreshing;
      if (signal.aborted) return;
      if (listed) return listed();
    }
    this.#refreshing = this.#refresh(signal, listed);
    try {
      await this.#refreshing;
    } finally {
      this.#refreshing = undefined;
    }
  }

  async #refresh(signal: AbortSignal, listed?: () => void): Promise<void> {
    // Each cursor sees a different instant. Only rows known at the start
    // can be proved missing by this walk. A notice may overtake any part,
    // including the lookup for confirmed deletions.
    const before = new Map(this.#actions.rows.map(row => [row.session, row]));
    const [listing] = await Promise.all([this.#listing(), this.#folders.read()]);
    if (signal.aborted) return;
    const lost = await this.#lost([...before.keys()], listing);
    if (signal.aborted) return;
    this.#removed(lost);
    // An open conversation can advance while the deletion lookup waits.
    const current = new Map(listing.map(row => [row.session, row]));
    for (const row of this.#actions.rows) {
      if (before.get(row.session) !== row && !older(row, current.get(row.session)))
        current.set(row.session, row);
    }
    const rows = [...current.values()].filter(row => !this.#deleted.has(row.session)).map(row => this.#newest(row));
    this.#titles.clear();
    for (const row of rows) this.#titles.set(row.session,row.title);
    this.#trash.learn(rows);
    this.#send?.({ type: "sessions", sessions: rows.map(row => {
      // List omits Steer. Keep the open turn's binding until changed() reads
      // its history below. The service still checks the exact worker and turn.
      const steer = this.#opened.has(row.session) && row.activity === "busy"
        ? this.#sessions.get(row.session)?.record?.summary.steer : undefined;
      // List tells the worker only of a session that a person can start again,
      // and of one that sleeps. For another one the last detail read stays
      // valid, but an ended worker behind new work is gone.
      const prior = this.#actions.row(row.session);
      const woke = prior?.worker?.state === "ended" && (row.last !== prior.last || row.activity === "busy");
      const worker = row.worker ?? (row.again === undefined && !woke ? prior?.worker : undefined);
      return this.#meta({ ...row, ...(worker ? { worker } : {}), ...(steer && !row.steer ? { steer } : {}) });
    }) });
    this.#models(rows);
    this.#contexts(rows, this.#send);
    listed?.();
    for (const row of rows) {
      if (signal.aborted) return;
      if (!this.#opened.has(row.session)) continue;
      if (this.#hidden && this.#growing?.session !== row.session && this.looking() !== row.session) {
        this.#deferredSessions.add(row.session);
        continue;
      }
      const known = this.#known(row.session);
      // A listing omits detail fields. A live follower already has these
      // and owns catch-up. Keep a deadline when its cursor falls behind.
      if (this.#growing?.session === row.session) {
        if (row.last > known.position && !this.#growing.timer) this.#expect(this.#growing);
        continue;
      }
      if (
        row.last > known.position ||
        unnumbered(row) !== unnumbered(known.record?.summary)
      ) {
        known.owed++;
        await this.changed(row.session);
      }
    }
  }

  async #prior(session: string, from: number, missing: Set<string>, cancel?: AbortSignal) {
    const projection = new Projection();
    // Walking backwards, keep only the newest activity per child until
    // we find the matching request on the other side of the page edge.
    const snapshots = new Map<string, ReadonlySet<string>>();
    let previous: Page | undefined;
    let before = from;
    // The start of a long turn can be far back: each step looks further ahead.
    for (let count = 1; missing.size !== 0; count = Math.min(count * 2, 4)) {
      this.#ahead(session, before, count, cancel);
      const page = await this.#service.transcript(session, { before }, cancel);
      previous ??= page;
      for (const frame of page.events.toReversed()) {
        const result = shown(session, frame);
        if (result.tag !== "envelope") continue;
        const key = edgeKey(result.envelope);
        if (key !== undefined && missing.delete(key)) {
          projection.keep(result.envelope, result.notice);
          projection.questions.project(result.envelope, frame, snapshots);
        } else if (result.envelope.kind === "update" && missing.size > Number(missing.has("phase"))) {
          projection.questions.project(result.envelope, frame, snapshots);
        }
      }
      before = page.events[0]?.position ?? page.first;
      if (before <= page.first) break;
    }
    return { projection, previous };
  }

  // The reader sizes its controls before trimming long histories. Reuse
  // complete text turns from the boundary read, with no extra request.
  // Stop at any clear, permission, tool or other stateful frame.
  #textTail(session: string, previous: Page): Page | undefined {
    let start = previous.events.length;
    for (let i = start - 1; i >= 0; --i) {
      const frame = previous.events[i];
      if (!frame) break;
      const result = shown(session, frame);
      if (result.tag !== "envelope" || result.notice !== undefined) break;
      const row = result.envelope;
      if (row.kind === "turn_end") start = i + 1;
      else if (row.kind !== "lifecycle" && updateOf(row) !== "user_message_chunk" &&
        updateOf(row) !== "agent_message_chunk") break;
    }
    if (start === previous.events.length) return;
    return { ...previous, events: previous.events.slice(start) };
  }

  // A metadata-only page must not make earlier rows unreachable.
  async #window(session: string, before?: number, bootstrap = false, cancel?: AbortSignal, cached = false, admitted?: Page) {
    const pages: Page[] = [];
    const opening = before === undefined;
    let prefix: Envelope | undefined;
    let budget = 4 * 1024 * 1024;
    for (;;) {
      // A running reply can fill the line with hundreds of KB before a
      // permission question gets a turn. Use two chunks for a new opening.
      // For a device copy, allow a weak-line page to overlap a nearby tail
      // without waiting for another read. Always reuse an in-flight request.
      const row = this.#known(session).shown;
      const sizeFirst = bootstrap && this.#service.adaptive && !this.#service.expects(session);
      const busy = row?.activity === "busy" && !row.approvals && !row.questions;
      const range = before !== undefined ? { before }
        : sizeFirst && cached ? { limit: 32 }
        : sizeFirst && busy ? { limit: 2 } : {};
      const read = admitted ?? await this.#service.transcript(session, range, cancel);
      admitted = undefined;
      // Nothing before a clear is shown again, here as on a page that saw it happen.
      const cleared = read.events.findLastIndex((event) => {
        const result = shown(session, event);
        return result.tag === "envelope" && updateOf(result.envelope) === "context_cleared";
      });
      const page = cleared < 0 ? read : { ...read, events: read.events.slice(cleared) };
      pages.unshift(page);
      const from = page.events[0]?.position ?? page.first;
      const reached = cleared >= 0 || from <= page.first;
      const rows = page.events.flatMap((event) => {
        const result = this.#shown(session, event);
        return result.tag === "envelope" ? [result.envelope] : [];
      });
      if (reached) return { pages, from, reached, projection: new Projection() };
      // A tail can start in the middle of the reply. Its first fragment
      // may already fill the phone, so viewport paging cannot be relied on
      // to fetch the rest. Walk back only across that reply, within budget.
      if (opening && !this.#service.adaptive && rows.length > 0 && pages.length < 8) {
        budget -= page.events.reduce((n, event) => n + event.frame.length, 0);
        const head = rows[0];
        if (head?.kind === "update" && updateOf(head) === "agent_message_chunk" && budget > 0) {
          const id = head.update["messageId"];
          if (!prefix || (prefix.kind === "update" && prefix.update["messageId"] === id &&
            rows.every((row) => row.kind === "update" && updateOf(row) === "agent_message_chunk" &&
              row.update["messageId"] === id))) {
            prefix = head;
            before = from;
            this.#ahead(session, before, Math.min(2 ** (pages.length - 1), 4, 8 - pages.length), cancel);
            continue;
          }
        }
      }
      if (rows.length > 0) {
        const missing = priorEdges(rows);
        const phaseOnly = missing.size === 1 && missing.has("phase");
        const { projection, previous } = await this.#prior(session, from, missing, cancel);
        if (bootstrap && phaseOnly && before === undefined && page.events.length === 128 && previous) {
          const tail = this.#textTail(session, previous);
          const first = tail?.events[0];
          if (tail && first && tail.events.length + rows.length > 200)
            return { pages: [tail, ...pages], from: first.position, reached, projection: new Projection() };
        }
        const check = projection.copy();
        if (rows.some((row) => check.keep(row))) return { pages, from, reached, projection };
      }
      before = from;
    }
  }

  // Only a service receipt establishes origin. A prefix is a hint that
  // history may have advanced while the transcript request was in flight.
  async #noticeHistory(session: string, pages: readonly Page[], asked?: Promise<unknown>): Promise<void> {
    // Nothing but the transcript is left of it.
    if (this.#deleted.has(session)) return;
    const known = this.#known(session);
    const missing = (): boolean =>
      pages.some((page) =>
        page.events.some(
          (e) =>
            (e.prompt?.startsWith("notice:") === true || e.prompt?.startsWith("agent-") === true) &&
            !known.added.has(e.prompt) &&
            known.record?.items.some((item) => item.prompt === e.prompt) !== true,
        ),
      );
    if (!missing()) return;
    await asked;
    if (missing()) await this.#history(session);
  }

  #shown(session: string, event: Frame) {
    const entry =
      event.prompt === undefined
        ? undefined
        : this.#sessions.get(session)?.notices.get(event.prompt);
    const result = shown(
      session,
      event,
      entry?.origin === undefined
        ? undefined
        : { entry, href: this.#children.link(session, entry.origin.child) },
      entry?.from_session !== undefined ||
        (event.prompt !== undefined && this.#sessions.get(session)?.added.has(event.prompt) === true),
    );
    if (result.tag === "envelope" && result.envelope.kind === "update" &&
        result.envelope.update["sessionUpdate"] === "available_commands_update") {
      const position = this.#known(session).record?.summary.commands;
      // Live frames arrive before changed() refreshes the summary. An older
      // advertised position (including zero) still permits the newer report.
      const update = completionUpdate(result.envelope.update, position !== undefined && event.position >= position);
      return { ...result, envelope: { ...result.envelope, update } };
    }
    if (result.tag === "envelope") this.replies.observe(result.envelope);
    if (result.tag === "envelope" && result.envelope.kind === "update" &&
        result.envelope.update["sessionUpdate"] === "cowboy_subagent") {
      const raw: unknown = JSON.parse(event.frame);
      const frame = record(raw) ? raw["frame"] : undefined;
      if (record(frame) && typeof frame["worker_epoch"] === "string" && typeof frame["runtime_seq"] === "number")
        this.children.remember(session, result.envelope.update, {
          worker: frame["worker_epoch"], sequence: frame["runtime_seq"], position: event.position,
        });
    }
    return result;
  }

  #probeSide(session: string): void {
    void this.#service.questions.probe(session, () => {
      const summary = this.#sessions.get(session)?.record?.summary;
      if (summary) this.#send?.({ type: "session_updated", session: this.#meta(summary) });
    });
  }
  // Use the page's general notice. A resource wait would incorrectly mark
  // the session as blocked, and a turn error would sound a failure alert.
  #memoryNotice(known: Known, summary: T_Summary): Json[] {
    if (!summary.memory_notice) {
      delete known.memoryNotice;
      return [];
    }
    if (known.memoryNotice === summary.memory_notice) return [];
    known.memoryNotice = summary.memory_notice;
    return [{ type: "error", message: summary.memory_notice }];
  }

  #draftNotice(known: Known): Json[] {
    const missed = known.drafts.items.filter(item => item.missed_in_trash);
    const ids = JSON.stringify(missed.map(item => item.id).sort());
    if (known.missedDrafts === ids) return [];
    known.missedDrafts = ids;
    if (!missed.length) return [];
    return [{ type: "error", message: missed.length === 1
      ? "Scheduled draft not sent. Its time passed in Trash. Check Drafts."
      : "Scheduled drafts not sent. Their times passed in Trash. Check Drafts." }];
  }

  async bootstrap(session: string, signal?: AbortSignal, cancel?: AbortSignal, cached = false): Promise<Json | undefined> {
    if (this.#deleted.has(session)) return;
    const generation = this.#generation;
    const start = performance.now();
    let expired = false;
    const ended = () => { expired = performance.now() - start >= 29_000; };
    signal?.addEventListener("abort", ended, { once: true });
    const early = this.#service.expects(session);
    return this.#serial(session, async () => {
      cancel?.throwIfAborted();
      const debt = this.#known(session).owed;
      const opening = this.#send && cached && this.#opening?.session === session ? this.#opening.page : undefined;
      if (this.#send) this.#opening = undefined;
      const asked = this.#history(session, false, !!opening, cancel);
      asked.catch(() => undefined);
      if (!this.#service.adaptive) this.#earlier(session, cancel);
      // Recheck authorization and position. A new frame, including a
      // clear, needs the ordinary window even if the page had a copy.
      const admitted = opening && (await asked).summary.last === opening.last &&
        this.#known(session).position === opening.last ? opening : undefined;
      let { pages, reached, projection } = await this.#window(session, undefined, true, cancel, cached, admitted);

      const history = await asked;
      // The pending decision may predate the first short read. Match by
      // request, not by the presence of an unrelated permission card.
      const pending = new Set<string>(history.items.flatMap(item => waitingApproval(item)?.request ?? []));
      let inspect = pages;
      while (pending.size && !reached) {
        for (const part of inspect) for (const event of part.events) {
          const entry = shown(session,event);
          if (entry.tag === "envelope" && entry.envelope.kind === "permission_request")
            pending.delete(await questionKey(entry.envelope.request_id) ?? "");
        }
        const before = inspect[0]?.events[0]?.position;
        if (!pending.size || !before) break;
        const olderWindow = await this.#window(session, before, false, cancel);
        inspect = olderWindow.pages;
        reached = olderWindow.reached;
        projection = olderWindow.projection;
        pages = [...inspect, ...pages];
      }
      await this.#noticeHistory(session, pages);
      cancel?.throwIfAborted();
      if (this.#deleted.has(session) || generation !== this.#generation) return;
      this.#known(session).projection = projection;
      this.#known(session).searchBudget = { pages: 8, bytes: 4 * 1024 * 1024 };
      this.#charge(session, pages);
      const events = pages.flatMap((page) => this.#take(session, page, false));
      this.#opened.add(session);
      this.#probeSide(session);
      const known = this.#known(session);
      if ("options" in history.summary && history.summary.last >= known.position)
        known.options = history.summary.options;
      const options = this.#told(session);
      const queue = await this.#queue(history, [], true, cancel);
      if (this.#deleted.has(session) || generation !== this.#generation) return;
      // The list can have shown more while the texts were read.
      const late = older(history.summary, known.shown);
      const row = this.#read(history);
      const result = {
        // The window can omit children. Ask for any still active in the
        // browser cache and leave stream reconciliation to the live line.
        ...(this.#observeChildren ? {
          subagent_state: {
            session_id: session, epoch: history.summary.worker?.attempt_id ?? session,
            incarnation: null, complete: false, watermark_seq: 0, items: [],
          },
        } : {}),
        messages: [
          { type: "snapshot", session_id: session, events, reached_start: reached },
          ...(options === undefined
            ? []
            : [{ type: "config_options", session_id: session, options }]),
          queue,
          { type: "session_updated", session: row },
          ...this.#memoryNotice(known, history.summary),
          ...this.#draftNotice(known),
        ],
      };
      // The original page discards the HTTP result after 30 s. Deliver
      // the completed read over its live line before any later changes.
      if (expired && this.#service.adaptive && generation === this.#generation) {
        for (const message of result.messages) this.#send?.(message);
      }
      const tail = pages[0];
      if (!this.#send && cached && this.#service.adaptive && !signal?.aborted && !cancel?.aborted &&
          pages.length === 1 && tail && tail.events.length <= 32 && plainTail(session, tail)) {
        this.#opening = { session, page: tail };
      }
      queueMicrotask(() => this.#grow(session));
      // What was asked for before the watch may miss a change nobody names.
      if ((early || late) && this.grows && this.looking() === session) {
        // The first follow line rechecks the record and sends every frame
        // since the snapshot, even if the watch missed the change.
        this.#grow(session);
        if (this.#growing?.session === session) {
          this.#expect(this.#growing, true);
          known.paid = Math.max(known.paid, debt);
        } else known.owed++;
      } else if (early || late) known.owed++;
      else known.paid = Math.max(known.paid, debt);
      if (this.#hidden && this.looking() !== session) this.#deferredSessions.add(session);
      // connect pays this debt after the watch and list arrive. Paying
      // earlier could consume a change with no live recipient.
      if (this.#send) queueMicrotask(() => this.#settle(session));
      return result;
    }).finally(() => signal?.removeEventListener("abort", ended));
  }

  /** A long turn needs the frames before the newest ones as well. The list says
   *  where these end, so both are asked for at once. A wrong guess is unused. */
  #earlier(session: string, cancel?: AbortSignal): void {
    const last = this.#actions.row(session)?.last ?? 0;
    this.#ahead(session, last - this.#service.tail(session) + 1, 1, cancel);
  }
  /** Older frames never change, and a page holds 128 of them unless they are
   *  large. A guess that does not fit is unused. */
  #ahead(session: string, before: number, count: number, cancel?: AbortSignal): void {
    if (this.#service.adaptive) return;
    for (let i = 0; i < count && before - i * 128 > 1; i++)
      this.#service.early("/v1/transcript", { session, limit: 128, before: before - i * 128 }, false, undefined, cancel);
  }

  /** The details the page shows beside the row of a session. */
  async info(session: string): Promise<Json | undefined> {
    const [place, history] = await Promise.all([
      details(this.#service, session),
      this.#history(session),
    ]);
    if (place?.session !== session) return undefined;
    const { source, directory, machine, account } = place;
    // The original info sheet merges the live row over the HTTP response.
    // Keep its workspace fields in the same projection on both transports.
    this.#locations.set(session, {
      ...(machine === undefined ? {} : { machine_id: machine }),
      ...(source === undefined ? {} : { workspace_source_path: source }),
      ...(directory === undefined ? {} : { cwd: directory }),
    });
    const meta = this.#meta(history.summary);
    this.#send?.({ type: "session_updated", session: this.#read(history) });
    return {
      ...meta,
      agent_id: agentId(history.summary.provider, account),
      ...(history.summary.agent ? {agent_id:history.summary.agent.id,agent_revision:history.summary.agent.revision}:{}),
      event_count: history.summary.last,
      queue_count: history.items.filter(queued).length,
      drafts_count: history.items.filter(kept).length + (await this.#drafts(history.summary)).length,
      next_info: {
        account,
        ...(machine === undefined ? {} : { machine_id: machine }),
        ...(source === undefined ? {} : { workspace_source_path: source }),
        cwd: directory ?? (source === undefined ? "Not recorded" : "Not prepared yet"),
      },
    };
  }

  /** A copy of one session, with its row as far as it can be read already. */
  async fork(source: string, body: unknown, linked = false): Promise<Copied & { readonly row?: Json }> {
    const copied = !linked && this.#actions.explain && record(body) && body["latest_completed"] === true
      ? await explain(this.#service, source, body)
      : await fork(this.#service, source, body, linked, this.#actions.row(source)?.agent,
          (account, project) => placeIn(this.#choice, account, project ?? this.#actions.row(source)?.project));
    if (copied.state !== "done") return copied;
    const history = await this.#history(copied.session).catch(() => undefined);
    return history === undefined ? copied : { ...copied, row: this.#meta(history.summary) };
  }
  async lineage(session: string): Promise<Json> {
    return { session_id: session, hops: await this.#hops(session), branches: this.#branches ? branches(this.#actions.rows, session) : [] };
  }
  async #hops(session: string): Promise<Json[]> {
    for (;;) {
      const hops = lineage(
        (id) => this.#actions.row(id),
        session,
        (id) => this.#deleted.get(id),
      );
      const last = hops.at(-1)?.["session_id"];
      if (
        typeof last !== "string" ||
        this.#actions.row(last) !== undefined ||
        this.#deleted.has(last) ||
        (await this.#lost([last], [])).length === 0
      )
        return hops;
    }
  }
  /** A page of the conversation before this session began, or undefined if it is not its own. */
  async inherited(session: string, hop: string, before: number): Promise<Json | undefined> {
    const edge = (await this.#hops(session)).find((it) => it["session_id"] === hop);
    const end = edge?.["before_seq"];
    if (typeof end !== "number") return undefined;
    return {
      ...(await this.older(hop, Math.min(before, end))),
      session_id: hop,
      edge_version: 1,
      is_sealed: true,
    };
  }

  /** One search at a time. While it runs only the newest text is kept. */
  async files(session: string, query: string): Promise<Found> {
    if (!this.#actions.files(session)) return { files: [] };
    const wanted = {};
    this.#wanted = wanted;
    await this.#searching;
    if (this.#wanted !== wanted) return { files: [] };
    const found = this.#service.files(session, query);
    this.#searching = found;
    return found;
  }

  calls(asked: { readonly session: string; readonly call?: string }): Promise<Response> {
    return answerCalls(asked, this.#actions.rows, (child) =>
      this.#serial(child, () => this.#history(child, true)), this.#service, (row) => this.#placed(row),
    );
  }

  async pages(request: PageRequest, signal: AbortSignal): Promise<Json | undefined> {
    const { session, source } = request;
    if (!this.#actions.row(session)) return;
    const edge = lineage((id) => this.#actions.row(id), session).find(
      (hop) => hop["session_id"] === source && hop["history_state"] === "live",
    );
    const end = edge?.["before_seq"];
    if (source !== session && typeof end !== "number") return;
    return questionPages(request, typeof end === "number" ? end : undefined,
      (before) => this.#projected(source, before), signal);
  }

  /** The answer of the last question for older frames. A page that gave up
   *  waiting asks the same again and finds it. */
  #back: { readonly session: string; readonly before: number; readonly answer: Promise<Json> } | undefined;
  #backwards: { session: string; before: number; pages: number } | undefined;

  older(session: string, before: number): Promise<Json> {
    const known = this.#known(session);
    const answer = this.#olderOnce(session, before).then((page) =>
      // Asked for, or even kept here, before the conversation was cleared.
      before <= known.cleared ? { events: [], next_before_seq: null, reached_start: true } : page);
    const goal = this.#goal;
    if (goal?.session === session)
      answer.then((page) => {
        const from = page["next_before_seq"];
        if (typeof from !== "number" || from <= goal.position) goal.reached();
      }, () => { if (--goal.tries === 0) goal.failed(); });
    return answer;
  }
  search(session: string, text: string, before: number | undefined, signal: AbortSignal): Promise<Hits> {
    return this.#service.search(session, text, before, signal);
  }
  /** The message a person wants to go to. Only the page knows where its part
   *  of the conversation begins: it may have kept more than this line has seen.
   *  Its next question for older messages is answered as far back as this one. */
  #goal: { readonly session: string; readonly position: number; readonly signal: AbortSignal;
    tries: number; readonly reached: () => void; readonly failed: () => void } | undefined;
  /** Ends once an answer has the message in it. */
  async reach(session: string, position: number, signal: AbortSignal): Promise<void> {
    signal.throwIfAborted();
    const { promise, resolve, reject } = Promise.withResolvers<void>();
    const ended = () => reject(new Error("Not wanted any more."));
    const goal = this.#goal = { session, position, signal, tries: 3, reached: resolve,
      failed: () => reject(new Error("The older messages were not read.")) };
    signal.addEventListener("abort", ended, { once: true });
    try {
      await promise;
    } finally {
      signal.removeEventListener("abort", ended);
      if (this.#goal === goal) this.#goal = undefined;
    }
  }
  /** Many pages at a time, in one answer without a gap. */
  async #backTo(session: string, before: number, position: number, signal: AbortSignal): Promise<Json> {
    const parts: Json[][] = [];
    let from = before;
    let reached = false;
    for (let size = 0; from > position && !reached && !signal.aborted && size < 64 * 1024 * 1024; ) {
      this.#ahead(session, from, Math.min(9, Math.ceil((from - position) / 128)));
      const page = await this.#projected(session, from);
      parts.unshift(page.rows);
      ({ from, reached } = page);
      size += page.size;
    }
    return { events: parts.flat(), next_before_seq: reached ? null : from, reached_start: reached };
  }
  #olderOnce(session: string, before: number): Promise<Json> {
    if (this.#back?.session === session && this.#back.before === before) return this.#back.answer;
    const goal = this.#goal?.session === session && this.#goal.position < before ? this.#goal : undefined;
    const answer = goal ? this.#backTo(session, before, goal.position, goal.signal) : this.#older(session, before);
    this.#back = { session, before, answer };
    answer.catch(() => {
      if (this.#back?.answer === answer) this.#back = undefined;
    });
    return answer;
  }
  /** Whoever scrolls back mostly goes on: each answer in a row holds twice as
   *  much as the one before, and its pages are asked for together. Each ends
   *  where the frames of the next one begin, so all are known at once. */
  async #older(session: string, before: number): Promise<Json> {
    const last = this.#backwards;
    const goesOn = last?.session === session && last.before === before;
    const count = goesOn && !this.#service.adaptive ? Math.min(last.pages * 2, 8) : 1;
    const start = performance.now();
    this.#ahead(session, before, count + 1);
    const events: Json[] = [];
    let from = before;
    let size = 0;
    for (let n = 0; ; ) {
      const page = await this.#projected(session, from);
      events.unshift(...page.rows);
      from = page.from;
      size += page.size;
      if (page.reached) return { events, next_before_seq: null, reached_start: true };
      // The page waits six seconds for an answer.
      if (++n >= count || size > 4 * 1024 * 1024 || performance.now() - start > 2500) break;
    }
    this.#backwards = { session, before: from, pages: count };
    this.#ahead(session, from, Math.min(count * 2, 8));
    return { events, next_before_seq: from, reached_start: false };
  }

  // Only automatic lookups have a budget. A press or scroll can always continue.
  canSeek(session: string): boolean {
    const left = this.#sessions.get(session)?.searchBudget;
    return !!left && left.pages > 0 && left.bytes > 0 && this.looking() === session;
  }
  #charge(session: string, pages: readonly Page[]): void {
    const left = this.#sessions.get(session)?.searchBudget;
    if (!left) return;
    left.pages -= pages.length;
    for (const page of pages) for (const event of page.events) left.bytes -= event.frame.length;
  }

  async #projected(session: string, before?: number) {
    const { pages, from, reached, projection } = await this.#window(session, before);
    this.#charge(session, pages);
    await this.#noticeHistory(session, pages);
    const reviewer = this.#known(session).record?.summary.review_model;
    return {
      rows: pages.flatMap((page) =>
        page.events.flatMap((event) => {
          const result = this.#shown(session, event);
          return result.tag === "envelope" && projection.keep(result.envelope, result.notice)
            ? [projection.questions.project(result.envelope, event, undefined, reviewer)]
            : [];
        }),
      ),
      from, reached,
      size: pages.reduce((sum, page) => sum + page.events.reduce((n, event) => n + event.frame.length, 0), 0),
    };
  }

  #take(session: string, page: Page, live: boolean): Json[] {
    if (live && this.#deleted.has(session)) return [];
    const known = this.#known(session);
    const events: Json[] = [];
    for (const event of page.events) {
      const result = this.#shown(session, event);
      switch (result.tag) {
        case "envelope":
          if (updateOf(result.envelope) === "context_cleared") {
            known.context = {};
            known.cleared = Math.max(known.cleared, event.position);
          }
          // A report since the compaction began is about the shorter context.
          if (updateOf(result.envelope) === "compaction_update") {
            const update = result.envelope.kind === "update" ? result.envelope.update : {};
            if (update["status"] === "in_progress") known.reported = false;
            else if (update["status"] === "completed" && !known.reported)
              known.context = { ...known.context, compacted: Date.now() };
          }
          if (!known.projection.keep(result.envelope, result.notice)) break;
          const envelope = known.projection.questions.project(result.envelope, event, undefined, known.record?.summary.review_model);
          if (envelope.cmid !== undefined) this.#echoed(known, envelope.cmid);
          if (live) this.#send?.({ type: "event", envelope });
          else events.push(envelope);
          break;
        case "options":
          known.options = result.options;
          if (live) this.#tell(session);
          break;
        case "context":
          known.reported = true;
          known.context = {
            usage: {
              used: result.used,
              size: result.size,
              raw: result.raw,
              observed_at_ms: result.at,
            },
          };
          break;
        case "error":
          if (live) this.#error(session, result.message);
          break;
        case "nothing":
          break;
      }
      known.position = Math.max(known.position, event.position);
    }
    return events;
  }

  #echoed(known: Known, prompt: string): void {
    known.echoed.add(prompt);
    for (const oldest of known.echoed) {
      if (known.echoed.size <= 64) break;
      known.echoed.delete(oldest);
    }
    // The next queue message of this session carries it.
    if (known.unseen.delete(prompt)) known.savedEdits.add(prompt);
  }

  // The page drops its own copy of a text once the queue confirms it, and keeps
  // a text that leaves the queue until the conversation shows it. A prompt that
  // an idle worker takes at once is in neither place for some seconds. Confirm
  // it with the conversation, at the latest when the page would give up too.
  async #confirmPrompt(session: string, operation: string): Promise<void> {
    const generation = this.#generation;
    const streamed = await this.#streamed(session, operation);
    if (generation !== this.#generation) return;
    const tell = (late: boolean) => this.#serial(session, async () => {
      const history = late || streamed === undefined ? await this.#catchUp(session, generation)
        : this.#known(session).record ?? await this.#catchUp(session, generation);
      if (history === undefined) return;
      const known = this.#known(session);
      const item = history.items.find((row) => row.prompt === operation);
      const between = !late && this.#opened.has(session) && item !== undefined &&
        !queued(item) && !kept(item) && !known.echoed.has(operation);
      if (between) {
        known.unseen.add(operation);
        setTimeout(() => {
          if (generation === this.#generation && known.unseen.delete(operation))
            tell(true).catch(() => undefined);
        }, ECHO_MS);
      }
      this.#send?.(await this.#queue(history, between ? [] : [operation]));
    });
    await tell(false);
  }

  #told(session: string): unknown {
    const known = this.#known(session);
    const options = this.#actions.shown(session, known.options);
    known.told = JSON.stringify(options);
    return options;
  }
  #tell(session: string): void {
    const before = this.#known(session).told;
    const options = this.#told(session);
    if (options !== undefined && this.#known(session).told !== before)
      this.#send?.({ type: "config_options", session_id: session, options });
  }

  /** A row names its model from these, also when nobody opens the session. */
  #models(rows: readonly T_Summary[]): void {
    for (const row of rows) {
      if (!("options" in row)) continue;
      const known = this.#known(row.session);
      if (row.last < known.position) continue;
      known.options = row.options;
      this.#tell(row.session);
    }
  }

  /** The new frames of an open conversation and the state of its messages, asked
   *  for together. A change after either answer has a notice of its own. */
  async #catchUp(session: string, generation: number): Promise<T_RecordPage | undefined> {
    this.#service.fresh(session);
    // Start the event read first. A permission request can be acted on
    // without waiting for the queue or side-question status.
    const asked = Promise.resolve().then(() => this.#history(session, false, true));
    asked.catch(() => undefined);
    if (this.#opened.has(session)) {
      const known = this.#known(session);
      let until: number | undefined;
      // After a cut much can be new. How much is known, so it comes at once.
      const missed = (last: number, from: number) => {
        for (let after = from, n = 0; after < last && n < 6; after += 128, n++)
          this.#service.early("/v1/transcript", { session, limit: 128, after });
      };
      const told = this.#actions.row(session)?.last ?? 0;
      if (told > known.position + 128) missed(told, known.position);
      for (;;) {
        if (until !== undefined && until > known.position + 128) missed(until, known.position);
        const page = await this.#service.transcript(session, { after: known.position });
        if (this.#generation !== generation) return undefined;
        await this.#noticeHistory(session, [page], asked);
        if (this.#generation !== generation) return undefined;
        until ??= page.last;
        this.#take(session, page, true);
        if (known.position >= until) break;
        if (page.events.length === 0) throw new Error("Transcript moved backwards.");
      }
      this.#probeSide(session);
    }
    const history = await asked;
    return this.#generation === generation ? history : undefined;
  }

  async changed(session: string): Promise<void> {
    try {
      await this.#changed(session);
    } catch (error) {
      const lost = await this.#lost([session], []);
      if (lost.length === 0) throw error;
      this.#removed(lost);
    }
  }
  async #changed(session: string): Promise<void> {
    const generation = this.#generation;
    return this.#serial(session, async () => {
      const known = this.#known(session);
      const debt = known.owed;
      const history = await this.#catchUp(session, generation);
      if (history === undefined) return;
      await this.#tellChange(session, history);
      known.paid = Math.max(known.paid, debt);
    });
  }
  async #tellChange(session: string, history: T_RecordPage): Promise<void> {
    const known = this.#known(session);
    while (older(history.summary, known.shown)) {
      if (this.#deleted.has(session)) return;
      history = await this.#history(session, false, true);
    }
    if (this.#deleted.has(session)) return;
    const summary = history.summary;
    const row = this.#read(history);
    // A hold on a disconnected device may arrive even after a successful
    // Resume. Explain the changed queue when the service reports it.
    if (known.resumed && history.pause_mark !== known.resumed.mark && (summary.paused || this.#stopHold(session))) {
      if (known.resumed.hold===known.hold)
        this.#error(session,"The queue was paused again after Resume. Check the queue before pressing Resume.");
      delete known.resumed;
    }
    if ("options" in summary && summary.last >= known.position) known.options = summary.options;
    this.#tell(session);
    this.#send?.({ type: "session_updated", session: row });
    for (const other of this.#trash.stale()) {
      const found = this.#actions.row(other);
      if (found !== undefined) this.#send?.({ type: "session_updated", session: this.#meta(found) });
    }
    this.#contexts([summary], this.#send);
    const queue = await this.#queue(history, []);
    if (this.#deleted.has(session)) return;
    this.#send?.(queue);
    if (this.#opened.has(session)) {
      for (const message of this.#memoryNotice(known, summary)) this.#send?.(message);
      for (const message of this.#draftNotice(known)) this.#send?.(message);
    }
  }

  async receive(message: Json): Promise<void> {
    const session = message["session_id"];
    if (message["type"] === "connection_probe") {
      this.#send?.(message);
      return;
    }
    const ids = message["folder_ids"];
    if ((message["type"] === "trash_items" || message["type"] === "restore_items") &&
        array(ids) && ids.length === 1 && typeof ids[0] === "string" &&
        array(message["session_ids"]) && !message["session_ids"].length) {
      const result = await this.#folders.trash(ids[0], message["type"] === "restore_items");
      if (!result.ok) this.#send?.({ type: "error", message: await result.text() });
      await this.refresh(new AbortController().signal);
      return;
    }
    if (listMessage(message))
      return this.#list.receive(message, (id) => this.#actions.row(id) !== undefined,
        (id, wish, operation) => this.manage(id, wish, operation), (m) => this.#send?.(m));
    const state = message["state"];
    if (message["type"] === "sync" && typeof state === "string" && state.startsWith("mobile-review:")) {
      if (!this.#reviewReady.has(state.slice(14))) return;
      const patch = this.review.apply(message);
      if (patch) this.#send?.(patch);
      return;
    }
    if (arranges(message)) return this.#folders.receive(message);
    if (typeof session !== "string" || !newSession(session)) return;
    try {
      await this.#receive(session, message);
    } catch {
      this.#error(session, "Unconfirmed. Check the conversation first.");
    }
  }

  async #receive(session: string, message: Json): Promise<void> {
    if (queueFrame(message["type"])) return this.#pageQueue(session, message);
    switch (message["type"]) {
      case "btw_cancel":
        return this.#service.questions.cancel(session, message);
      case "btw_discard":
        return this.#service.questions.discard(session, message["conversation_id"]);
      case "btw_ask":
        return this.#service.questions.ask(session, message, (event) => this.#send?.(event));
      case "cancel_subagent":
        return this.children.stop(session, message["subagent_session_id"]);
      case "submit":
        return this.#enqueue(session, message);
      case "schedule_draft":
      case "unschedule_draft":
        if (!this.#actions.scheduleDraft) return this.#error(session, LATER);
        return this.#timeDraft(session, message);
      case "reorder_drafts": {
        if (!this.#actions.draftOrder) return this.#error(session, LATER);
        const { drafts, record } = this.#known(session);
        const { changes: expected, items } = drafts;
        const order = message["order"];
        // Kept prompts are projected above drafts and have no editable draft row.
        const fixed = record?.items.filter(kept).map(item => item.prompt) ?? [];
        const ids = new Set<string>(items.map(item => item.id));
        const valid = array(order) && order.length === fixed.length + items.length &&
          fixed.every((id, i) => order[i] === id) && items.length > 1 &&
          order.slice(fixed.length).every(id => typeof id === "string" && ids.delete(id));
        return this.#serial(session, async () => {
          const result = valid
            ? await this.#service.reorderDrafts({session, expected, order: order.slice(fixed.length)})
            : "changed";
          const patch = await this.#queue(await this.#history(session), []);
          const saved = this.#known(session).drafts.items;
          if (result === "changed" && !(valid && saved.length === items.length &&
              saved.every((d,i) => order[fixed.length+i] === d.id)))
            this.#error(session, "Check the current draft order. Nothing was changed.");
          if (result === "trashed") this.#error(session, TRASHED);
          if (result === "unknown") this.#error(session, "Draft order unconfirmed. Check the list before moving again.");
          this.#send?.(patch);
        });
      }
      case "activate_all_drafts":
        return this.#activateAll(session);
      case "move_draft": {
        const to = message["to_session"];
        if (!this.#actions.moveDraft || typeof to !== "string" || !newSession(to))
          return this.#error(session, LATER);
        const item = this.#known(session).drafts.items.find((d) => d.id === message["id"]);
        if (!item) return this.#error(session, "Check the original draft before moving it.");
        const draft = { id: item.id, revision: item.revision };
        const moved = await this.#service.moveDraft({
          session, to_session: to, draft, operation: "c-" + crypto.randomUUID(),
        }).catch(() => false);
        await Promise.all([this.changed(session), this.changed(to)]);
        if (moved === "trashed") this.#error(session, "One of these sessions is in Trash. Restore it to move the draft.");
        else if (!moved) this.#error(session, "Move unconfirmed. Check both sessions’ drafts.");
        return;
      }
      case "edit_draft":
      case "add_draft":
        // The page keeps a text of unknown delivery with its reason. It is no draft.
        if (this.#actions.drafts && message["kept_reason"] === undefined)
          return this.#saveDraft(session, message);
        return this.#error(session, LATER);
      case "set_config_option": {
        const reason = await this.#actions.set(session, message);
        if (reason !== undefined) this.#error(session, reason);
        return;
      }
      case "permission": {
        const key = await questionKey(message["request_id"]);
        const matches = this.#known(session).record?.items.filter(
          (entry) => waitingApproval(entry)?.request === key,
        );
        const item = matches?.length === 1 ? matches[0] : undefined;
        const question = item === undefined ? undefined : waitingApproval(item);
        const choice =
          question === undefined ? undefined : chosen(question.options, message["option_id"]);
        if (question === undefined || choice === undefined)
          return this.#error(session, "No single open question matches this choice.");
        if (choice.answer !== undefined && Array.from(choice.answer).length > ANSWER_LIMIT)
          return this.#error(session, "This answer is too long. Nothing was sent.");
        await this.#act(session, {
          tag: "approve",
          operation: `c-${crypto.randomUUID()}`,
          session,
          epoch: question.epoch,
          sequence: question.sequence,
          request: question.request,
          ...choice,
        });
        return;
      }
      // Like the old socket, ResumeTurn is inert. Only explicit Resume
      // (set_paused) can lift a hold. CancelSubmitted never stops a turn.
      case "resume_turn":
        return;
      case "cancel_submitted": {
        const cmid = message["cmid"];
        if (typeof cmid !== "string" || !cmid) return;
        const history = this.#known(session).record ?? await this.#history(session);
        const edit = await pageEdit({ type: "remove_queued", id: cmid }, history, [], this.#actions);
        if (edit?.kind !== "withdraw") return;
        const result = await editQueue(this.#service, session, history, edit);
        if (result.state === "unclear") this.#error(session, "Queue change unconfirmed. Check before acting again.");
        await this.changed(session);
        return;
      }
      case "cancel": {
        this.#known(session).hold++;
        // An older page may still show an idle snapshot. Keep an explicit
        // running target pinned, even if the worker has since moved on.
        const cached = this.#known(session).record;
        const record = cached?.items.some(active)
          ? cached
          : await this.#history(session).catch(() => undefined);
        if (record === undefined)
          return this.#error(session, "Could not read the session. Nothing was stopped.");
        const running = record.items.filter(active);
        const item = running.length === 1 ? running[0] : undefined;
        if (item === undefined) return this.#error(session, "Nothing is running.");
        await this.#act(session, {
          tag: "stop",
          turn_only: true,
          operation: `c-${crypto.randomUUID()}`,
          session,
          prompt: item.prompt,
        });
        return;
      }
      case "set_paused": {
        const paused = message["paused"];
        if (!this.#actions.queueControl || typeof paused !== "boolean")
          return this.#error(session, "Queue control is unavailable.");
        const { reason } = await this.edit(session, { kind: "pause", paused });
        if (reason !== undefined) this.#error(session, reason);
        return;
      }
      case "reset_session": {
        const { reason } = await this.manage(session, { kind: "clear_conversation" });
        if (reason !== undefined) this.#error(session, reason.replace(/^not accepted: /, ""));
        return;
      }
      case "open_session":
        return;
      default:
        // Never silent: what the service cannot do yet is said, not swallowed.
        return this.#error(session, LATER);
    }
  }

  async steer(session: string, prompt: string, text: string, operation: string): Promise<Outcome> {
    try {
      return await this.#actions.steer(
        session,
        prompt,
        text,
        operation,
        this.#receipts ?? window.localStorage,
        this.canSubmit,
      );
    } catch {
      return { state: "unclear", reason: "Could not confirm Steer. Keep the text." };
    }
  }
  /** An undelivered prompt of the history, shown among the drafts but not saved as one. */
  undelivered(session: string, id: string): boolean {
    const { drafts, record } = this.#known(session);
    return !drafts.items.some(d => d.id === id) && record?.items.some(item => item.prompt === id && kept(item)) === true;
  }
  /** Reads the queue again whatever the answer was: it shows what is true. */
  // Undo can arrive after a reload, before this session has been opened.
  async undoCopy(session: string, id: string, body: unknown): Promise<Response> {
    const kept = () => Response.json({ error: "This draft was edited, scheduled, sent or removed; it has been kept" }, {status:409});
    if (!newSession(session) || !this.#actions.drafts || !record(body) || !array(body["content"])) return kept();
    const known = this.#known(session);
    if (!known.drafts.items.some(d => d.id === id))
      await this.#drafts((await this.#history(session)).summary);
    const draft = known.drafts.items.find(d => d.id === id);
    if (!draft || draft.schedule || draft.text !== body["text"] || !(await sameParts(body, draft.content))) return kept();
    const result = await this.edit(session, {kind:"drop_draft", draft:{id:draft.id, revision:draft.revision}});
    if (result.state === "unclear") return new Response(result.reason, {status:503});
    return result.state === "done" ? new Response(null, {status:204}) : kept();
  }

  async edit(session: string, edit: Edit): Promise<Edited> {
    if (!newSession(session)) return { state: "refused", reason: "Not a new session." };
    const known = this.#known(session);
    if (edit.kind === "pause") {
      if (!edit.paused) return this.#resumeQueue(session);
      known.hold++;
    }
    if ((edit.kind === "send_draft" || edit.kind === "send_now") && this.canSubmit?.(session) === false)
      return { state: "refused", reason: WRONG_TARGET };
    const before = known.record?.pause_mark;
    const run = () => editQueue(this.#service, session, known.record && this.#seen(session, known.record), edit, known.drafts.items);
    const result = await (edit.kind === "pause" && !known.record?.pause_mark ? this.#control(known, run) : run());
    // "Send & pause" waits ten seconds for this mark, then keeps the text.
    // The answer proves the pause at that time. A slow read of the session
    // must not cost the text, but a read which already came knows better.
    const row = this.#actions.row(session);
    if (edit.kind === "pause" && edit.paused && result.state === "done" && row && before && known.record?.pause_mark === before)
      this.#send?.({ type: "session_updated", session: this.#meta({ ...row, paused: true }) });
    await this.changed(session).catch(() => undefined);
    return result;
  }
  /** Reads the session again whatever the answer was: it shows what is true. */
  async delivery(session: string, path: string, operation: string | undefined, req: Request): Promise<Response> {
    const known = this.#known(session);
    // A watch update can still be reading the transcript. The first history
    // page already knows the exact target. Never retarget a captured choice,
    // publish a stale reply over a newer row, or touch the queue cursor here.
    const shown = this.#actions.row(session);
    if (path === "delivery-options" && shown?.activity === "busy" &&
        (shown.provider === "codex" || shown.provider === "antigravity") &&
        !shown.steer?.target && this.#opened.has(session) &&
        !shown.holds?.length && !shown.issue && !req.signal.aborted) {
      const generation = this.#generation;
      const answer = await this.#service.command({tag:"history",session}).catch(() => undefined);
      const latest = answer?.tag === "ok" && answer.response.tag === "record" ? answer.response.summary : undefined;
      if (latest?.session === session && latest.activity === "busy" && latest.steer?.target &&
          latest.provider === shown.provider && !latest.holds?.length && !latest.issue && latest.last >= shown.last &&
          (!shown.wrap || (shown.wrap.worker_epoch === latest.steer.target.worker_epoch &&
            shown.wrap.turn_id === latest.steer.target.turn_id)) &&
          !req.signal.aborted && generation === this.#generation && this.#actions.row(session) === shown)
        this.#send?.({type:"session_updated",session:this.#meta({...shown,steer:latest.steer})});
    }
    return delivery(this.#service, this.#actions.row(session), path, operation, req, this.#posted, this.#receipts,
      this.#steerSource ? { history: known.record, drafts: known.drafts.items } : undefined,
      known.record?.queue?.editing, this.#actions.deliveryPolicy, this.canSubmit, known.refusedSteers);
  }

  async reload(session: string, method: string, confirm: boolean, req?:Request): Promise<Response> {
    const row = this.#actions.row(session);
    if (!row) return new Response(LATER, { status: 409 });
    if (method === "POST" && row.issue && (queuedEnd(row) || row.issue.input_id.startsWith("worker:check:")) && (!req || !new URL(req.url).search))
      return new Response(row.issue.reason, { status: 409 });
    // A returned worker can already be marked busy. The old page
    // confirms an active Reload then, but no turn may be stopped here.
    const returned = launchAction(row) === "End again";
    if (method === "POST" && ((!confirm && (!req || !new URL(req.url).search)) ||
        (returned && confirm && (!req || new URL(req.url).search === "?confirm_active_turn=true")))) {
      if (returned && !this.#reload) return new Response(LATER, { status: 409 });
      const resume = async () => {
        const result = await this.manage(session, { kind: "resume" });
        return result.state === "done" ? new Response(null, { status: 202 })
          : new Response(result.reason, { status: result.state === "refused" ? 409 : 503 });
      };
      if (this.#reload && launchAction(row)) {
        const answer = await recoverLaunch(this.#service, row, () => this.#history(session),
          resume, req?.signal ?? new AbortController().signal)
          .catch(() => new Response("Cannot confirm worker state.", { status: 503 }));
        await this.changed(session).catch(() => undefined);
        return answer;
      }
      if (row.trashed_ms !== undefined || row.holds?.length || row.again === "held" ||
          row.again === "going" || row.start.tag === "unknown")
        return new Response("Check the session and account before retrying.", { status: 409 });
      const attempt = deliveryAttempt(row);
      if (attempt) {
        const answer = await endDelivery(this.#service, session, attempt, () => this.#history(session))
          .catch(() => new Response("Cannot confirm worker state.", { status: 503 }));
        // End may still be queued behind background work. Show the service's
        // current reason even if the change notification was lost.
        if (answer.ok) await this.changed(session).catch(() => undefined);
        return answer;
      }
      if (row.issue?.input_id?.startsWith("worker:missing:") || row.worker?.state === "ending" ||
          row.worker?.state === "unknown")
        return new Response("Worker exit is unconfirmed. Check the conversation.", { status: 409 });
      if (row.start.tag === "refused" || row.again === "offered") {
        return resume();
      }
    }
    if (!this.#reload) return new Response(LATER, { status: 409 });
    const plan=this.#updates ? this.#actions.row(session)?.update : undefined;
    const policy=this.#automatic ? this.#actions.row(session)?.automatic : undefined;
    const automatic_updates=policy?.enabled;
    if(req && (method==="PUT" || new URL(req.url).searchParams.has("upgrade_provider"))) {
      const answer=await updateProvider(this.#service,session,req,plan,policy);
      if(answer.ok) await this.changed(session).catch(()=>undefined);
      return answer;
    }
    if (method==="GET" && plan) return Response.json({automatic_updates,current_version:plan.current,upgrade_available:true,target_version:plan.version,target_digest:plan.target});
    if (method === "GET") return Response.json({ automatic_updates, current_version: "", upgrade_available: false });
    const running = this.#known(session).record?.items.filter(active);
    const prompt = running?.length === 1 ? running[0]?.prompt : undefined;
    const run = () => reload(this.#service, session, confirm, prompt, () => this.#history(session),
      known.record && this.#seen(session, known.record).pause_mark);
    const known = this.#known(session);
    if (confirm) known.hold++;
    return (confirm && !known.record?.pause_mark ? this.#control(known, run) : run())
      .catch(() => new Response("Cannot confirm reload.", { status: 503 }));
  }

  async folderOnly(id: string, undo: boolean, receipt?: string): Promise<Response> {
    return this.#folders.trash(id, undo, true, receipt, this.loginOwner());
  }

  async detach(session: string, body: unknown): Promise<Response> {
    const response = await this.#folders.detach(session, body);
    if (response.ok) await this.changed(session).catch(() => undefined);
    return response;
  }

  // On an older service order holds after a Resume on the wire. Never hold this
  // place during the retry delay or the read that decides whether to retry.
  #control<T>(known: Known, run: () => Promise<T>): Promise<T> {
    const result = known.control.then(run);
    known.control = result.then(() => {}, () => {});
    return result;
  }

  // A final worker report may still be ahead of Resume. Only a definite
  // pre-admission refusal permits another attempt, under the original ID.
  async #resumeQueue(session: string): Promise<Changed> {
    const generation = this.#generation;
    const known = this.#known(session);
    const hold = known.hold;
    const superseded = () => generation !== this.#generation || hold !== known.hold;
    // The list can show a hold before history identifies which command releases it.
    const found = known.record ?? await this.#history(session).catch(() => undefined);
    if (!found || generation !== this.#generation) return { state: "refused", reason: LATER };
    const first = await this.#unseen(session, found);
    if (first) return first;
    const original = this.#seen(session, found);
    const local = !this.ledger?.() && original.pause_mark ? await this.#service.held(session) : undefined;
    const own = original.pause_mark && follows(local,original.pause_mark) ? local : undefined;
    const stopped = this.#stopHold(session) || !!own?.stop;
    const mark = own?.mark ?? original.pause_mark;
    const operation = "c-" + crypto.randomUUID();
    const resume = async () => {
      const run = async (): Promise<Changed> => {
        if (superseded()) return { state: "refused" };
        return stopped
          ? change(this.#service, session, { kind: "resume", ...(mark ? {pause_mark: mark} : {}) }, operation)
          : editQueue(this.#service, session, own ? {...original,pause_mark:own.mark} : original, { kind: "pause", paused: false }, known.drafts.items, operation);
      };
      const result = await (mark ? run() : this.#control(known, run));
      if (!superseded() && result.state==="done" && mark) known.resumed={mark, hold};
      if (!superseded()) await this.changed(session).catch(() => undefined);
      return result;
    };
    let result = await resume();
    const repeat = mayRepeat("/v1/commands", {tag:"resume"}, {source:original.summary.provider});
    for (let i = 0; repeat && !this.ledger?.() && i < 10 && result.state === "refused" && result.reason === BUSY; i++) {
      if (superseded()) break;
      await new Promise(resolve => setTimeout(resolve, this.busyMs));
      if (superseded()) break;
      const current = await this.#history(session).catch(() => undefined);
      if (current && !superseded() && current.pause_mark !== mark) {
        await this.changed(session).catch(() => undefined);
        return {state:"refused", reason:"The queue was paused again. Check the queue before pressing Resume."};
      }
      if (!current || superseded() || this.#stopHold(session) !== stopped ||
          current.summary.paused !== original.summary.paused ||
          (!stopped && (!original.summary.paused || !current.summary.paused ||
            JSON.stringify(current.queue?.prompts) !== JSON.stringify(original.queue?.prompts))) ||
          current.summary.last !== original.summary.last ||
          current.summary.worker?.attempt_id !== original.summary.worker?.attempt_id ||
          JSON.stringify(current.stopped_queue) !== JSON.stringify(original.stopped_queue)) break;
      result = await resume();
    }
    if (result.reason !== BUSY) return result;
    return superseded() ? { state: "refused" } : { state: "refused", reason: "The session is busy. Press Resume again." };
  }

  async manage(session: string, wish: Change, operation?: string): Promise<Changed> {
    if (!newSession(session)) return { state: "refused", reason: "Not a new session." };
    let move = wish.kind === "restore" ? this.#trash.restores(session) : wish;
    if (typeof move === "string") return { state: "refused", reason: move };
    const known = wish.kind === "trash" ? this.#trash.before(session) : undefined;
    if (move.kind === "resume") {
      const found = this.#known(session).record ?? await this.#history(session).catch(() => undefined);
      if (!found) return {state:"refused", reason:LATER};
      const first = await this.#unseen(session, found);
      if (first) return first;
      const page = this.#seen(session, found);
      if (page.pause_mark) {
        const local = this.ledger?.() ? undefined : await this.#service.held(session);
        move = { ...move, pause_mark: local && follows(local,page.pause_mark) ? local.mark : page.pause_mark };
      }
    }
    // The page's list shows at once what its own person takes back.
    const back = (wanted: boolean) => typeof window === "undefined" ||
      window.dispatchEvent(new CustomEvent("matrix-session-return", { detail: { id: session, wanted } }));
    if (wish.kind === "restore" || wish.kind === "trash") back(wish.kind === "restore");
    const { trashed, ...result } = await change(this.#service, session, move, operation);
    if (wish.kind === "restore" && result.state === "refused") back(false);
    if (known && result.state === "done") this.#trash.moved(session, trashed, known);
    if (wish.kind === "restore" && result.state === "done") await this.#folders.read().catch(() => undefined);
    await this.changed(session).catch(() => undefined);
    return result;
  }
  /** The GUI repeats this from its outbox. The operation then stores nothing new. */
  async #saveDraft(session: string, message: Json): Promise<void> {
    const known = this.#known(session);
    const id = message["type"] === "edit_draft" ? message["id"] : undefined;
    const save: DraftSave = { source: known.drafts.items.find((d) => d.id === id) };
    if (typeof id === "string") known.saving.set(id, save);
    try {
      await this.#serial(session, () => this.#storeDraft(session, message, save));
    } finally {
      if (typeof id === "string" && known.saving.get(id) === save) known.saving.delete(id);
    }
  }

  async #storeDraft(session: string, message: Json, save: DraftSave): Promise<void> {
    const operation = message["cmid"];
    if (typeof operation !== "string") return this.#error(session, "Missing message ID.");
    const reject = (reason: string): void =>
      this.#send?.({
        type: "command_result",
        session_id: session,
        cmid: operation,
        outcome: "rejected",
        message: reason,
      });
    const editing = message["type"] === "edit_draft";
    const source = save.source;
    // The original editor replaces all attachments with its visible blocks.
    if (source && this.#known(session).drafts.incomplete.has(source.id))
      return reject("Attachment unavailable. Reopen the session before editing. The draft was not changed.");
    if (editing && (!source || !array(message["content"])))
      return reject("Check the draft and its attachments before editing.");
    const text = message["text"];
    const stored = await this.#putDraft(session, operation, text, message["content"] ?? [], source);
    if (stored === "unclear")
      return this.#error(session, "Draft not confirmed yet. The text stays on this device.");
    if (stored !== "stored") {
      reject(stored.reason);
      // The held-delivery panel doesn't show the row's refusal. Repeat it
      // in the session on each explicit save, including a recovery copy.
      if (stored.reason !== TRASHED && array(message["content"]) &&
          message["content"].some(part => record(part) && part["type"] !== "text"))
        this.#error(session, stored.reason);
      return;
    }
    const patch = await this.#queue(await this.#history(session), [operation]);
    if (source) {
      const current = this.#known(session).drafts.items.find((d) => d.id === source.id);
      if (current && current.revision === source.revision + 1 && current.text === text)
        save.savedRevision = current.revision;
    }
    this.#send?.(patch);
  }

  async #putDraft(
    session: string, operation: string, text: unknown, content: unknown, source?: T_Draft,
  ): Promise<"stored" | "unclear" | { readonly reason: string }> {
    const parts = await prepare(content, text).catch(() => undefined);
    if (parts === undefined) {
      if (typeof text !== "string") return { reason: "Missing draft text. The draft was not saved." };
      if (new TextEncoder().encode(text).length > 262144)
        return { reason: "Draft text exceeds 256 KiB. Shorten it before saving." };
      return { reason: "Could not read the draft attachments. Check the files before saving." };
    }
    if (parts.length && !this.#actions.uploads)
      return { reason: "Attachment uploads are off. The draft and files stay on this device. Retry when uploads are available." };
    for (const part of parts) {
      let status: number | undefined;
      if (!(await this.#service.upload(session, part, code => { status = code; }))) {
        const why = status === 403 ? "Attachment upload denied." :
          status === 413 ? "Attachment too large." :
          status === 429 ? "Too many uploads. Try again later." :
          status === undefined ? "Attachment upload not confirmed." : "Attachment upload refused (HTTP " + status + ").";
        return { reason: this.#lies(session) ?? why + " Check Drafts before trying again." };
      }
    }
    const answer = await this.#service.command({
      tag: "save_draft",
      ...(source ? { draft: { id: source.id, revision: source.revision } } : {}),
      operation,
      session,
      text,
      ...(parts.length > 0 ? { content: parts.map((p) => p.part) } : {}),
    });
    if (answer.tag === "signed_out") return { reason: "Sign in again. The draft was not saved." };
    if (answer.tag === "refused") {
      // The page itself shows the reason only in the list of drafts.
      if (answer.reason === TRASHED)
        this.#error(session, "This session is in Trash. Restore it to continue. The text stays on this device.");
      return { reason: answer.reason.replace(/^not accepted: /, "") };
    }
    return acknowledged(answer, "stored", session, operation)
      ? "stored"
      : "unclear";
  }

  // A new draft with its own operation does not depend on the history
  // read that may still be blocking publication of this fork.
  async keepReview(session: string, operation: string, text: string): Promise<boolean> {
    if (!this.#actions.drafts || !newSession(session)) return false;
    if (await this.#putDraft(session, operation, text, []) !== "stored") return false;
    void this.changed(session).catch(() => undefined);
    return true;
  }

  /** Saves a text of an earlier release as a draft. True only once it is stored. */
  async keepText(session: string, operation: string, text: string, content: unknown): Promise<boolean> {
    if (!this.#actions.drafts || !newSession(session)) return false;
    const stored = await this.#serial(session, () => this.#putDraft(session, operation, text, content));
    if (stored !== "stored") return false;
    await this.changed(session).catch(() => undefined);
    return true;
  }

  // The original page activates in display order. Keep the revision and
  // hold at the press, never pick up a later addition or a recovery row.
  async #activateAll(session: string): Promise<void> {
    const known = this.#known(session);
    const { drafts, hold } = known;
    const generation = this.#generation;
    const ledger = this.#here();
    const press = pressed(this.#presses?.press(session));
    if (!this.#actions.drafts || !drafts.items.length) return;
    for (const source of drafts.items) {
      if (source.id.startsWith("recovery-")) continue;
      if (generation !== this.#generation || ledger !== this.#here()) return;
      const row = this.#actions.row(session);
      if (!row || row.holds?.length || known.hold !== hold || known.saving.has(source.id) ||
          drafts.incomplete.has(source.id) || this.canSubmit?.(session) === false) {
        this.#error(session, "Check the draft and its attachments before sending.");
        break;
      }
      const result = await editQueue(this.#service, session, known.record, {
        kind: "send_draft", draft: {id:source.id, revision:source.revision}, text:source.text,
      }, drafts.items, "c-" + crypto.randomUUID(), undefined, press);
      if (result.state !== "done") {
        this.#error(session, result.reason ?? "Queue change unconfirmed. Check before acting again.");
        break;
      }
    }
    if (generation === this.#generation) await this.changed(session);
  }

  async #pageQueue(session: string, message: Json): Promise<void> {
    if (message["type"] === "set_queue_editing") {
      const leases = this.#leases;
      if (!leases) return;
      return this.#serial(session, async () => {
        if (leases !== this.#leases) return;
        await leases.set(session, message);
        this.#send?.(await this.#queue(await this.#history(session), []));
      });
    }
    const cmid = message["cmid"];
    const reject = (reason: string): void => {
      if (typeof cmid === "string")
        this.#send?.({ type: "command_result", session_id: session, cmid, outcome: "rejected", message: reason });
      else this.#error(session, reason);
    };
    const oneShot = message["type"] === "clear_queue" || message["type"] === "reorder_queue" ||
      message["type"] === "queued_to_draft";
    if (!oneShot && (typeof cmid !== "string" || !cmid)) return reject("Missing operation ID.");
    const operation = typeof cmid === "string" ? cmid : "c-" + crypto.randomUUID();
    const key = "matrix.queue." + JSON.stringify([session, operation]);
    const storage = this.#receipts ?? (typeof window === "undefined" ? undefined : window.localStorage);
    const known = this.#known(session);
    const { record, drafts: shown } = known;
    // Skill expansion sends edit and activate back to back. Only the exact
    // revision saved by that edit may replace the one the person saw.
    const id = message["id"];
    const save = message["type"] === "activate_draft" && typeof id === "string" ? known.saving.get(id) : undefined;
    await this.#serial(session, async () => {
      const drafts = save ? known.drafts : shown;
      const posted = this.#posted.has(key) || storage?.getItem(key) === "1";
      // Loading a retained prompt into the composer sends a copy. The
      // page then tries to retire the source as if it were a saved draft.
      // Only retire that rowless cleanup. Never settle a posted operation.
      if (!posted && message["type"] === "remove_draft" && typeof id === "string" &&
          !drafts.items.some(d => d.id === id) &&
          record?.items.some(item => item.prompt === id && item.origin === undefined && item.moved !== true &&
            item.state.tag === "kept" && item.state.reason === "Removed from the queue by a person.")) {
        this.#send?.({ type: "command_result", session_id: session, cmid, outcome: "stale",
          message: "The original is a retained queue message. There is no saved draft to remove." });
        return;
      }
      if (!posted && save && (save.savedRevision === undefined ||
          !drafts.items.some((d) => d.id === id && d.revision === save.savedRevision)))
        return reject("Draft save not confirmed or draft changed. Check the draft before sending.");
      if (!posted && this.#actions.row(session)?.holds?.length &&
          (message["type"] === "activate_draft" || message["type"] === "request_send_queued"))
        return reject("Account on hold. Check the account before retrying.");
      const from = pressedAt(message["press"]);
      if (!posted && message["type"] === "activate_draft" && from && this.#here() && from !== this.#here())
        return reject(`${from === NEVER_READ ? "" : "The service was restored. "}Check the draft before sending.`);
      const edit = posted ? { kind: "check" as const, operation } :
        await pageEdit(message, record, drafts.items, this.#actions);
      if ((edit?.kind === "send_draft" || edit?.kind === "send_now") && this.canSubmit?.(session) === false)
        return reject(WRONG_TARGET);
      if (!edit) return reject("This change is unavailable. Check the current queue and attachments.");
      let result = await editQueue(this.#service, session, record, edit, drafts.items, operation, () => {
        if (typeof cmid === "string") {
          storage?.setItem(key, "1");
          this.#posted.add(key);
        }
      }, pressed(message["press"]));
      if (edit.kind === "replace" && result.state === "unclear") {
        // A matching row alone could be another device's edit. Ask only
        // for this operation's receipt, never repeat the replacement.
        result = await editQueue(this.#service, session, record, { kind: "check", operation });
      }
      // The original page recovers an edit of a departed row as a draft.
      // Never infer this from a missing row, a lost answer or another refusal.
      if (result.dispatched && this.#actions.drafts) {
        this.#send?.({ type: "command_result", session_id: session, cmid, outcome: "stale",
          message: result.reason });
      } else if (result.state === "refused") reject(result.reason ?? "Queue change refused.");
      if (result.state === "unclear") this.#error(session, "Queue change unconfirmed. Check before acting again.");
      if (message["type"] === "edit_queued" && result.state === "done") {
        this.#known(session).savedEdits.add(operation);
        const history = await this.#history(session).catch(() => this.#history(session));
        this.#send?.(await this.#queue(history, []));
        return;
      }
      const confirmed = result.state === "done" && typeof cmid === "string" ? [cmid] : [];
      this.#send?.(await this.#queue(await this.#history(session), confirmed));
    });
  }

  async #timeDraft(session: string, message: Json): Promise<void> {
    const item = this.#known(session).drafts.items.find((d) => d.id === message["id"]);
    const cancel = message["type"] === "unschedule_draft";
    if ((cancel || message["id"] !== undefined) && item === undefined)
      return this.#error(session, "Check the draft before changing its schedule.");
    const operation = message["cmid"] ?? (item && "c-" + crypto.randomUUID());
    if (typeof operation !== "string") return this.#error(session, "Missing draft operation.");
    const text = message["text"];
    const parts = cancel ? [] : await prepare(message["content"] ?? [], text);
    for (const part of parts)
      if (!(await this.#service.upload(session, part))) return this.#error(session, this.#lies(session) ?? "Upload unconfirmed.");
    const answer = await this.#service.timeDraft({
      operation,
      session,
      ...(item ? { draft: { id: item.id, revision: item.revision } } : {}),
      ...(cancel ? {} : {
        text,
        ...(parts.length ? { content: parts.map((p) => p.part) } : {}),
        schedule: { fire_at_ms: message["fire_at_ms"], delivery: message["delivery"] ?? "back" },
      }),
    });
    if (answer.tag === "refused") {
      if (!item) this.#send?.({ type: "command_result", session_id: session, cmid: operation,
        outcome: "rejected", message: answer.reason });
      return this.#error(session, answer.reason);
    }
    if (answer.tag !== "ok") return this.#error(session, "Schedule unconfirmed. Check the draft.");
    await this.#serial(session, async () => {
      this.#send?.(await this.#queue(await this.#history(session), [operation]));
    });
  }

  ledger?: () => string | undefined;
  keepPrevious?: (mark:string,prompt:Record<string,unknown>,content:unknown)=>Promise<void>;
  waitForSelection?: (session: string, operation: string) => Promise<void> | undefined;
  recover?: (session: string, operation: string, reason: string, valid: () => boolean) => void;
  navigation?: () => Promise<void> | undefined;
  steerOnly?: (session: string, operation: string, text: unknown) => boolean;
  canSubmit?: (session: string, operation?: string) => boolean;

  // The page replays a durable outbox in a burst. Keep prompt order separate
  // from the snapshot cursor: confirmation itself needs that cursor, and a
  // busy writer must not delay Stop or a different session.
  async #enqueue(session: string, message: Json, confirmedReview?: () => void): Promise<void> {
    const operation = message["cmid"];
    if (typeof operation !== "string") return this.#error(session, "Missing message ID.");
    const batch = this.#submissions.get(session) ?? {tail: Promise.resolve(true), operations: new Set<string>()};
    if (batch.operations.has(operation)) return;
    batch.operations.add(operation);
    this.#submissions.set(session, batch);
    // Let the original page keep its sending state while the shared outbox
    // is busy. Use the last snapshot, never acknowledge on a timer.
    const prior = this.#known(session).record;
    if (prior && batch.operations.size === 1)
      void this.#serial(session, async () => {
        if (batch.operations.size) this.#send?.(await this.#queue(this.#known(session).record ?? prior, []));
      }).catch(() => undefined);
    const generation = this.#generation;
    const current = () => generation === this.#generation;
    const reject = (reason: string): void => {
      if (!current()) return;
      this.#send?.({
        type: "command_result", session_id: session, cmid: operation,
        outcome: "rejected", message: reason,
      });
    };
    const previous = batch.tail;
    const next = previous.then(ready => {
      if (!current()) return;
      return this.#submit(session, message, operation, reject, current, ready, confirmedReview);
    });
    // A receipt for a later prompt cannot clear an earlier gap. Only writes
    // wait for acceptance. A slow or failed history refresh never blocks them.
    const tail = next.then(refresh => refresh ? previous : false, () => false);
    batch.tail = tail;
    try {
      const refresh = await next;
      batch.operations.delete(operation);
      if (current() && refresh) await refresh();
    } finally {
      if (batch.tail === tail && this.#submissions.get(session) === batch)
        this.#submissions.delete(session);
    }
  }

  // Page-local only. A receipt confirms one attachment, never the prompt.
  readonly #uploads = new Map<string, { done: number; total: number }>();
  uploadProgress(session: string, operation: string): { done: number; total: number } | undefined {
    const progress = this.#uploads.get(submitKey(session, operation));
    return progress && { ...progress };
  }
  #uploadChanged(): void {
    if (typeof window !== "undefined") window.dispatchEvent(new Event("matrix-upload-progress"));
  }

  /** Whether the service has every one of them. Two are on their way at once,
   *  so that the next need not wait for the receipt of the one before. */
  async #uploaded(session: string, operation: string, parts: Awaited<ReturnType<typeof prepare>>): Promise<boolean> {
    if (!parts.length) return true;
    const key = submitKey(session, operation);
    const progress = { done: 0, total: parts.length };
    this.#uploads.set(key, progress);
    this.#uploadChanged();
    const under = new Map<string, Promise<boolean>>();
    let next = 0;
    let all = true;
    const lane = async (): Promise<void> => {
      for (let part = parts[next++]; all && part !== undefined; part = parts[next++]) {
        const { digest } = part.part;
        // The same file twice is one row of the service.
        await under.get(digest);
        const answer = this.#service.upload(session, part);
        under.set(digest, answer);
        if (!(await answer)) all = false;
        else if (this.#uploads.get(key) === progress) {
          progress.done++;
          if (progress.done < progress.total) this.#uploadChanged();
        }
      }
    };
    try {
      await Promise.all([lane(), lane()]);
      return all;
    } finally {
      if (this.#uploads.get(key) === progress) {
        this.#uploads.delete(key);
        this.#uploadChanged();
      }
    }
  }

  async #submit(
    session: string, message: Json, operation: string,
    refuse: (reason: string) => void, current: () => boolean, ready: boolean, confirmedReview?: () => void,
  ): Promise<(() => Promise<void>) | void> {
    const content = message["content"];
    const front = message["front"] === true;
    const wrap = message["wrap_up"] === true ? message["wrap_up_target"] : undefined;
    // The GUI can replay its outbox even after a page restart. Mark before
    // calling fetch. On a cut, look up that operation before any decision.
    const key = submitKey(session, operation);
    const storage =
      this.#receipts ?? (typeof window === "undefined" ? undefined : window.localStorage);
    // Earlier pages used either value for a possibly posted operation.
    const sent = (): boolean => this.#posted.has(key) || ["1","2"].includes(storage?.getItem(key) ?? "");
    const reject = (reason: string): void => {
      const text = message["text"];
      if (!current() || !this.recover || confirmedReview || sent() || typeof text !== "string") return refuse(reason);
      const detail = reason + " Text: " + new TextEncoder().encode(text).length + " bytes.";
      refuse(detail);
      this.recover?.(session, operation, detail, () => current() && !sent());
    };
    if (message["force"] === true || (message["wrap_up"] === true && (!front || !wrap)))
      return reject("Only submission for the next turn is supported.");
    // A rejection parks the row in Drafts on reload. A posted operation
    // needs its own lookup even when an earlier receipt is missing.
    const original = storage?.getItem(key);
    // The conversation the person wrote to. A restore can put another one in
    // its place under the same ID, so only its own ledger takes the text by
    // itself. Without one a person decides.
    const from = original === "1" || original === "2" ? undefined : pressedAt(message["press"], original);
    if (from !== undefined && from !== this.#here() && (from !== NEVER_READ || this.#here())) {
      if (!this.#here()) return this.#error(session,"Check the connection before sending.");
      if (this.keepPrevious) {
        storage?.setItem(key, "waiting:" + from);
        await this.keepPrevious(from,{tag:"prompt",session,operation,text:message["text"],
          ...(front?{front}:{}),...(wrap?{wrap}:{}),...pressed(message["press"])},content??[]);
        return async()=>undefined;
      }
      return this.#error(session,"The service was restored. Check first.");
    }
    const posted = sent();
    if (!ready && !posted)
      return reject("Waiting for an earlier message. Check it first, then retry in order.");
    const selection = posted ? undefined : this.waitForSelection?.(session, operation);
    if (selection) {
      await selection;
      if (!current()) return;
    }
    if (!sent() && this.canSubmit?.(session, operation) === false)
      return reject(WRONG_TARGET);
    // The original page can fall back to an ordinary prompt before even
    // posting a Steer, e.g. when the desktop rechecks a changed target.
    if (!sent() && this.steerOnly?.(session, operation, message["text"])) {
      const reason = "Not delivered to the selected turn. Choose Next turn to queue this message.";
      reject(reason);
      return this.#error(session, reason);
    }
    if (!sent() && this.#actions.row(session)?.holds?.length)
      return reject("Account on hold. Check the account before retrying.");
    if (!sent() && front && !this.#actions.sendFirst)
      return reject("Sending first is unavailable. Nothing sent.");
    // Mark an attachment synchronously, before hashing yields to another
    // outbox replay. A replay missing any block must not post just the text.
    const pending = (): string | undefined =>
      storage?.getItem(key) === "" || storage?.getItem(key)?.startsWith("waiting:") ? undefined : (storage?.getItem(key) ?? this.#pending.get(key));
    const markPending = (mark: string): void => {
      storage?.setItem(key, mark);
      this.#pending.set(key, mark);
    };
    const hasParts = array(content) && content.length > 0;
    if (
      !sent() &&
      !this.#actions.uploads &&
      (hasParts ||
        (typeof message["text"] === "string" &&
          new TextEncoder().encode(message["text"]).length > 8192))
    )
      return reject("Attachments and long prompts are unavailable. Nothing sent.");
    if (!sent() && pending() === undefined && hasParts) markPending("upload");
    if (!sent() && pending() !== undefined && !hasParts)
      return reject("Missing attachments. Nothing sent.");
    let problem = "Invalid attachment. Check the file type and contents.";
    const parts = await prepare(content ?? [], message["text"]).catch((error: unknown) => {
      if (error instanceof PromptProblem) problem = error.message;
      return undefined;
    });
    if (parts === undefined && sent())
      return this.#error(session, "Delivery unconfirmed. Check the conversation first.");
    if (parts === undefined || (!sent() && parts.length && !this.#actions.uploads))
      return reject((parts ? "Attachments are unavailable." : problem) + " Nothing sent.");
    const refs = parts.map((p) => p.part);
    if (!sent()) {
      const previous = pending();
      const mark = JSON.stringify(refs);
      if (
        previous !== undefined &&
        (refs.length === 0 || (previous.startsWith("[") && previous !== mark))
      )
        return reject("Attachments changed. Nothing sent.");
      if (parts.length > 0) markPending(mark);
      if (!(await this.#uploaded(session, operation, parts)) && !sent())
        return reject(this.#lies(session) ??
          "Attachment upload not confirmed. Nothing sent. Keep the attachments and try again.",
        );
    }
    // A live list can release this outbox while WebKit is replacing the page.
    // Leave an unposted operation in the durable outbox for the next document.
    // If navigation is cancelled, recheck ownership before its first POST.
    const leaving = this.navigation?.();
    if (leaving && !sent()) await leaving;
    if (!current()) return;
    const already = posted || sent();
    // The conversation may have changed while preparing attachments.
    if (!already && this.canSubmit?.(session, operation) === false) return reject(WRONG_TARGET);
    // What the service never accepted may be sent under the same ID, by a person.
    const release = (): void => {
      const awaiting = this.#known(session).awaiting;
      if (awaiting.get(operation) === "") awaiting.delete(operation);
      this.#posted.delete(key);
      if (refs.length) return markPending(JSON.stringify(refs));
      if (storage?.removeItem !== undefined) storage.removeItem(key);
      else storage?.setItem(key, "");
    };
    const markPosted = (): void => {
      const mark = !confirmedReview && this.ledger?.();
      storage?.setItem(key, mark ? "waiting:" + mark : "1");
      this.#posted.add(key);
      this.#pending.delete(key);
      // The watch can beat the receipt. Never restart an evidence timer
      // when the receipt eventually arrives.
      this.#known(session).awaiting.set(operation, "");
    };
    if (!already) markPosted();
    const prompt = {
      tag: "prompt",
      operation,
      session,
      text: message["text"],
      ...(refs.length > 0 ? { content: refs } : {}),
      ...(front ? { front } : {}),
      ...(wrap ? { wrap } : {}),
      ...pressed(message["press"]),
    };
    const request = already ? { tag: "lookup", operation, session } : prompt;
    let answer = await this.#service.command(request);
    // The service stored nothing and names the way: the same operation again.
    // A worker that just started reports for a moment.
    for (let i = 0; !this.ledger?.() && current() && !already && answer.tag === "refused" && answer.reason === BUSY && i < 10; i++) {
      // A reload in this pause owns a definitely unposted operation.
      // Never clear a newer tab's marker when the old timer wakes.
      release();
      await new Promise((resolve) => setTimeout(resolve, this.busyMs));
      if (!current() || sent()) return;
      if (this.canSubmit?.(session, operation) === false) return refuse(WRONG_TARGET);
      markPosted();
      answer = await this.#service.command(request);
    }
    if (!already && answer.tag === "signed_out") {
      release();
      return refuse("Sign in again. Your prompt was not sent.");
    }
    if (!already && answer.tag === "refused") {
      release();
      if (answer.takenBack || answer.reason.endsWith("Machine or worker unavailable. Paid prompt not sent. Send when ready.")) reject(answer.reason);
      else refuse(answer.reason);
      // A closed request leaves no delivery gap for the next prompt.
      if (this.ledger?.()) return async () => undefined;
      return;
    }
    if (!current()) return;
    const response = answer.tag === "ok" ? answer.response : undefined;
    const matches = (receipt: T_Response | undefined): boolean =>
      promptMatches(receipt, session, operation, message["text"], refs);
    const confirmPrompt = () => this.#confirmPrompt(session, operation);
    const confirmed = already ? matches(response) : acknowledged(answer, "accepted", session, operation);
    if (!confirmed) {
      // Unmarked legacy entries carry no restore proof. Inspect only.
      if (answer.tag === "refused" && answer.reason === "operation closed")
        return refuse("Taken back. It can never run.");
      if (confirmedReview || this.#settling.has(key)) return;
      this.#error(session, "Delivery unconfirmed. Check the conversation first.");
      this.#settling.add(key);
      void this.#lookupPrompt(session, operation, matches).then(outcome => {
        if (current() && outcome === "confirmed") return confirmPrompt();
        return;
      }).catch(() => undefined).finally(() => this.#settling.delete(key));
      return;
    }
    confirmedReview?.();
    return confirmPrompt;
  }

  async submitReview(message: Json): Promise<boolean> {
    const session = message["session_id"];
    if (typeof session !== "string" || !newSession(session)) return false;
    let confirmed = false;
    await this.#enqueue(session, message, () => { confirmed = true; })
      .catch(() => this.#error(session, "Check the fork for the result."));
    return confirmed;
  }

  async deletedFork(session: string): Promise<boolean> {
    if (this.#deleted.has(session)) return true;
    // Absence from a list or a failed read is not evidence of deletion.
    return this.#deletes && (await gone(this.#service, [session])).some(row => row.session === session);
  }

  reviewOutcome(
    session: string, operation: string,
  ): Promise<"confirmed" | "never" | "unknown" | "deleted"> {
    // A queued question can be edited. Its identity remains the original
    // prompt operation in the same fork, even when the visible text changes.
    return this.#lookupPrompt(session, operation, receipt =>
      receipt.tag === "lookup_result" && receipt.operation === operation &&
      receipt.record.summary.session === session &&
      receipt.record.items.some(item => item.prompt === operation), true);
  }

  async #lookupPrompt(
    session: string, operation: string, matches: (response: T_Response) => boolean, review = false,
  ): Promise<"confirmed" | "never" | "unknown" | "deleted"> {
    const generation = this.#generation;
    do {
      await new Promise(resolve => setTimeout(resolve,this.settleMs));
      if (generation !== this.#generation) return "unknown";
      const answer = await this.#service.command({ tag: "lookup", operation, session });
      if (generation !== this.#generation) return "unknown";
      if (answer.tag === "ok" && matches(answer.response)) return "confirmed";
      // A fork can disappear while this watch stays open.
      if (review && answer.tag !== "ok" && await this.deletedFork(session)) return "deleted";
      if (generation !== this.#generation) return "unknown";
      if (answer.tag === "refused" && answer.reason === "operation closed") return "never";
    } while (review);
    return "unknown";
  }

  async #act(session: string, request: Json): Promise<void> {
    const answer = await this.#service.command(request);
    if (answer.tag === "refused") return this.#error(session, answer.reason);
    if (!acknowledged(answer, "accepted", session, request["operation"]))
      return this.#error(session, "Unconfirmed. Check the conversation first.");
    // The stream brings the state after it, and only such a one counts.
    const order = answer.tag === "ok" ? answer.order : undefined;
    if (order !== undefined && await this.#brought(session, ({ summary }) => (summary.order ?? 0) > order)) return;
    await this.changed(session);
  }

  #lies(session: string): string | undefined {
    return this.#actions.row(session)?.trashed_ms === undefined ? undefined : TRASHED;
  }
  #error(session: string, message: string): void {
    this.#send?.({ type: "error", session_id: session, message });
  }
}
