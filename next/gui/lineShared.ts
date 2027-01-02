import { paidReturn } from "./paid.ts";
import { callLine, isNotice, source } from "./notices.ts";
import { decisionId } from "./questions.ts";
// The GUI keeps its connection code. This object stands where its server line was
// and answers from the new service instead.
import { array } from "../crates/service/contract.generated.ts";
import { UnavailablePicture } from "./uploads.ts";
import type {
  T_Approval,
  T_Draft,
  T_Entry,
  T_Response,
  T_RecordPage,
  T_PageCursor,
  T_Summary,
} from "../crates/service/contract.generated.ts";
import { Service } from "./service.ts";
import {
  type Json,
  type Envelope,
  type Page,
  Projection,
  shown,
} from "./wire.ts";

export const WRONG_TARGET = "Check the open conversation. Nothing was sent.";
export function promptMatches(
  receipt: T_Response | undefined, session: string, operation: string, text: unknown, refs: readonly unknown[],
): boolean {
  return receipt?.tag === "lookup_result" && receipt.operation === operation &&
    receipt.record.summary.session === session &&
    receipt.record.items.some(item => item.prompt === operation && item.text === text &&
      JSON.stringify(item.content ?? []) === JSON.stringify(refs));
}

export type Send = (message: Json) => void;
/** The drafts at one count of their changes, with the rows the GUI has of them. */
export interface Drafts {
  readonly changes: number;
  readonly incomplete: ReadonlySet<string>;
  readonly items: readonly T_Draft[];
  readonly rows: readonly Json[];
}
export const NO_DRAFTS: Drafts = { changes: 0, incomplete: new Set(), items: [], rows: [] };
export interface DraftSave {
  readonly source: T_Draft | undefined;
  savedRevision?: number;
}

export interface Known {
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
export const older = (row: T_Summary, than: T_Summary | undefined): boolean =>
  row.order !== undefined && than?.order !== undefined && row.order < than.order;
export const unnumbered = (row: T_Summary | undefined): string => JSON.stringify({ ...row, order: undefined, review_model: undefined });

/** The stream of the conversation that is seen. */
export interface Growing {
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

export const waitingApproval = (item: T_Entry): T_Approval | undefined => {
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
export const BUSY = "not accepted: session busy, retry with the same operation ID";
/** The GUI puts the content of a form behind its option, the service takes it apart. */
export const chosen = (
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
export const updateOf = (envelope: Envelope): unknown =>
  envelope.kind === "update" ? envelope.update["sessionUpdate"] : undefined;
export const active = (item: T_Entry): boolean =>
  item.state.tag === "running" ||
  item.state.tag === "sending" ||
  waitingApproval(item) !== undefined;
export const queued = (item: T_Entry): boolean =>
  item.state.tag === "held" ||
  (item.state.tag === "waiting" &&
    item.state.reason.tag !== "approval" &&
    item.state.reason.tag !== "unknown");
export const unclear = (item: T_Entry): boolean =>
  item.state.tag === "unknown" ||
  (item.state.tag === "waiting" && item.state.reason.tag === "unknown");
// Explicit queue decisions have moved=true (a separate draft exists) or
// moved=false (discarded). Keep recoverable text with no such decision.
export const kept = (item: T_Entry): boolean =>
  !paidReturn(item) && item.state.tag === "kept" && !isNotice(item) && item.moved === undefined;
// Omit failed previews only. The original service records retain every reference.
export async function previews(service: Service, session: string, content: T_Draft["content"]):Promise<{content:NonNullable<Awaited<ReturnType<Service["attachment"]>>>[];unavailable:boolean}>{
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

export const row = async (item: T_Entry, service: Service, session: string, title?: string): Promise<Json> => {
  const kept = item.state.tag === "kept";
  const reason = item.state.tag === "kept" || item.state.tag === "held"
    ? item.state.reason
    : item.state.tag === "waiting" && item.state.reason.tag === "unavailable"
      ? item.state.reason.reason
      : undefined;
  const { content, unavailable } = await previews(service, session, item.content);
  const detail = unavailable ? [reason, "Attachment unavailable"].filter(Boolean).join(" · ") : reason;
  const from = isNotice(item) ? source(item.prompt, item.text) ?? "session_notice" : undefined;
  return {
    id: item.prompt,
    text: from === "managed_call" ? callLine(item.text, title) : item.text,
    content,
    ...(detail === undefined ? {} : kept ? { kept_reason: detail } : { wait_reason: detail }),
    ...(from === undefined
      ? { cmid: item.prompt, origin: item.from_session === undefined ? { kind: "owner" } : { kind: "peer", from_session: item.from_session } }
      : {
          // The old page reads the one line of a call from this ID and these words.
          cmid: (from === "managed_call" ? "call-notice:" : "session-notice:") + item.prompt.slice("notice:".length),
          origin: { kind: "cowboy", source: from },
        }),
  };
};

/** What the Machine settles by itself within seconds, in the words of the old
 *  page (src/core/wait_reason.rs). Every other refusal of the floor needs a person. */
export const NETWORK_WAIT: ReadonlyMap<string, string> = new Map([
  ["Machine disconnected", "waiting for Machine connection"],
  ["Waiting for a signed floor observation", "waiting for the Machine network check"],
  ["The Machine withdrew its floor observation", "waiting for the Machine network check"],
  ["The floor observation is stale or the clocks disagree", "waiting for the Machine network check"],
]);

// Who took a prompt out of the queue, in the words of the service.
export const REMOVED: string[] = ["Removed from the queue by a person.", "Removed from the queue by an agent."];
const MOVED = ["Moved to drafts by a person.", "Moved to drafts by an agent."];

// A doubtful send is neither a draft nor a queued prompt. Keep its text
// beside the warning without making it available to the queue dispatcher.
export function waitingReason(item: T_Entry): string[] {
  const { state, text } = item;
  // A completed withdrawal is history, not a resource wait. The retained
  // text and its reason still belong in Drafts. Preserve all other holds.
  if (state.tag === "kept" && (REMOVED.includes(state.reason) || MOVED.includes(state.reason))) return [];
  if (isNotice(item) && state.tag === "kept")
    return [(source(item.prompt, text) === "managed_call" ? "Call notice" : "Session notice") + " retained. " + state.reason + " " + text];
  const evidence = state.tag === "waiting" ? state.reason : state;
  switch (evidence.tag) {
    case "unknown":
      return ["Delivery unconfirmed. Check before sending again. " + text];
    case "kept":
      return evidence.reason === "Paid prompt handled by a person." || evidence.reason === "Paid prompt not sent." ? [] : [evidence.reason];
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

export type Receipts = Pick<Storage, "getItem" | "setItem"> & Partial<Pick<Storage, "removeItem">>;

/** As long as the page keeps a text that left the queue without a trace. */
export const ECHO_MS = 8000;

export class DraftRevisionChanged extends Error {}


/** Requests for the list at one time: the whole list of about 140 sessions.
 *  They share one connection, so more of them cost no more waits. */
export const AT_ONCE = 12;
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
export function plainTail(session: string, page: Page): boolean {
  let left = 128 * 1024;
  return page.events.length > 0 && page.events.every(frame => {
    left -= frame.frame.length;
    if (left < 0 || frame.card != null || (frame.answer != null && frame.answer !== "")) return false;
    const row = shown(session, frame);
    if (row.tag !== "envelope") return false;
    const event = row.envelope;
    if (event.kind === "turn_end" || event.kind === "lifecycle") return true;
    const kind = updateOf(event);
    return kind === "agent_message_chunk" || kind === "agent_thought_chunk" ||
      (kind === "user_message_chunk" && frame.prompt !== undefined);
  });
}
