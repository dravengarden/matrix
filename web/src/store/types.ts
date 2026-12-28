import type { ArgsOf } from "@cowboy/state-sync";
import { type Attachment, buildContentBlocks } from "../attachments";
import { type DeliveryOrigin, type DeliveryStatus, SENDING_STALL_MS } from "../localFirstDelivery.ts";
import { type MobileReviewState, mobileReviewMutators } from "../mobileReviewState";
import type { NativeDeliveryState } from "../nativeDeliveryState";
import { type ClientCapacity, type ConfigOption, type ContentBlock, type DraftSchedule, type Envelope, type MachineSummary, type SessionMeta, type WireDeliveryOrigin } from "../protocol";
import { type DraftActivation, type QueueValue, type QueuedSendArgs, queueMutators } from "../queueMutators.ts";
import { type OrderList, type TitleMap } from "../sessionDerivation";
import { type SessionFoldersValue } from "../sessionFolders";
import { type UsageSnapshot } from "../usageLimits";
import { newUuid } from "../uuid";
import { type WrapUpOutboxFields } from "../wrapUpDelivery";
import { type Mutators } from "@cowboy/state-sync";

/// One notification slot — the App's snackbar shows the latest. We monotonically
/// bump `seq` even on repeat messages so the UI can re-trigger the open
/// animation for the same text (e.g. user sets mode twice fast).
export interface ErrorNotice {
  seq: number;
  sessionId?: string;
  message: string;
  /** Snackbar severity — defaults to "error" when absent. */
  severity?: "error" | "warning" | "info";
}

/// One staged message — a queued prompt or a draft. SERVER-AUTHORITATIVE: the
/// daemon owns the per-session queue/drafts and the drain (next-on-turn-end), so
/// every connected terminal renders the same list (these used to be client-local
/// localStorage, which never synced across devices). The store receives the
/// canonical lists via the `queues` broadcast and mutates them by sending
/// commands; it never drains or serializes locally. `id` is assigned by the
/// daemon; `attachments` are reconstructed from the wire content blocks for
/// display / re-edit.
export interface QueuedMessage extends WrapUpOutboxFields, NativeDeliveryState {
  /** Original prompt outcome, independent of the local draft's sync status. */
  retainedReason?: string;
  /** Why the new Matrix does not send this waiting message now. */
  waitReason?: string;
  /** Names one state of a draft of the new Matrix. */
  revision?: number;
  /** Local-only native delivery intent; restored outboxes only read its receipt. */
  nativeDelivery?: "current_turn" | "next_checkpoint" | "interrupt";
  id: string;
  text: string;
  /** Staged image / file attachments (reconstructed from the message's ACP
   *  content blocks). Empty for a plain text prompt. */
  attachments: Attachment[];
  rawContent?: readonly unknown[];
  /** Client message id. On a server row it's echoed back so the originating
   *  client can match its optimistic copy by id (never text). On a LOCAL
   *  optimistic row it's the id we minted. */
  cmid?: string;
  /** Set ONLY on a local optimistic row awaiting/failed daemon confirmation:
   *  `committing` (durable local save), `pending` (waiting for connection),
   *  `sending` (awaiting service confirmation), or `failed`. A confirmed server
   *  row carries no status. */
  status?: DeliveryStatus;
  /** Why this local delivery needs attention (a refusal or stalled phase). */
  failure?: string;
  /** Where this local row came from, so a failed send can return there. */
  origin?: DeliveryOrigin;
  /** Server-authoritative C-auth content provenance from `WireQueued.origin`. */
  serverOrigin?: WireDeliveryOrigin;
  /** Present only on a DRAFT with a future fire time — the server auto-activates
   *  it then. Drives the draft-row clock chip. Absent on plain drafts. */
  schedule?: DraftSchedule;
}

export interface State {
  connected: boolean;
  activeCapacity?: ClientCapacity;
  sessions: SessionMeta[];
  sessionsById: ReadonlyMap<string, SessionMeta>;
  // Durable Machine registry projected by the Controller over the same product
  // WebSocket. Retain it across disconnects: transport loss is not evidence
  // that every enrolled Machine disappeared.
  machines: readonly MachineSummary[];
  /** Controller-owned account usage, pushed on every change. */
  usage: UsageSnapshot | null;
  machinesLoaded: boolean;
  machinesRevision: number;
  // session_id → seq-ordered, deduped event log
  timelines: Map<string, Envelope[]>;
  // session_ids whose history `snapshot` has arrived. Distinguishes "history
  // still loading" from "loaded, genuinely empty", so the transcript shows a
  // loading skeleton only during the initial fetch — not for an empty session.
  hydrated: Set<string>;
  // session_id → history pagination state. `reachedStart` = the loaded window
  // already includes the very first event; `loadingOlder` = a page fetch is in
  // flight (one at a time); `nextPage` = the next (older) seq-aligned page index
  // to fetch, DECREMENTED each load. Tracked (not recomputed from the oldest
  // seq) so a seq gap at a page boundary can't stall progress.
  pagination: Map<string, { reachedStart: boolean; loadingOlder: boolean; beforeSeq: number | null }>;
  // True once the first "sessions" list has arrived. Lets the UI tell "no
  // sessions yet (still loading)" from "loaded — the persisted focus is gone".
  sessionsLoaded: boolean;
  // session_id → agent-advertised configOptions array (mode/model/effort)
  configOptions: Map<string, ConfigOption[]>;
  // session_id → ordered prompts waiting for the current turn to finish.
  // Server-authoritative (the `queues` broadcast); the daemon drains them.
  queues: Map<string, QueuedMessage[]>;
  // session_id → parked DRAFT messages: composed but not committed to send.
  // Server-authoritative + persisted in SQLite, so they sync across every
  // terminal and survive a daemon restart.
  drafts: Map<string, QueuedMessage[]>;
  // session_id → LOCAL optimistic CHAT bubbles (submit-when-idle → transcript)
  // awaiting the daemon's user-echo. Purely client-side, NOT synced/persisted;
  // reconciled away when their `cmid` lands (the user-echo Envelope, or — for a
  // wrong busy/idle guess — the queue `sync_patch`). Queue + drafts optimism now
  // lives in the per-session queue sync clients (see `qClient`), not here.
  optimisticMessages: Map<string, QueuedMessage[]>;
  lastError?: ErrorNotice;
  // session_id → title from the "title" state-sync channel. Source
  // of title truth on the client: overlaid onto SessionMeta.title by
  // `deriveSessions`, so an optimistic rename shows instantly and every terminal
  // converges on the arbiter's `sync_patch`. Ids absent here fall back to the
  // broadcast SessionMeta.title.
  titleOverrides: Record<string, string>;
  // Sessions-sidebar folder tree + explicit placements from the "folders"
  // state-sync channel (docs/sessions-folders.md). Overlaid onto the session
  // list by `buildSessionTree` in the sidebar; never mutates `sessions`.
  sessionFolders: SessionFoldersValue;
  sessionFoldersReady: boolean;
  /** Sessions in Trash (docs/sessions-folders.md#trash), in the same title +
   *  order overlay as `sessions`, which never contains them. */
  trashedSessions: SessionMeta[];
  /** The complete `"folders"` value, trashed folders included. Only the Trash
   *  view reads it; every live surface reads `sessionFolders`. */
  trashFolders: SessionFoldersValue;
  workspaceOrder: readonly string[];
  /** What the server cannot read now, so the sidebar says so instead of looking empty. */
  sidebarUnavailable: SidebarUnavailable;
  // Mobile-only code-review workspace state. The daemon persists and syncs it
  // across Mobile clients; Desktop UI never reads or writes this field.
  mobileReviewStates: Record<string, MobileReviewState>;
  mobileReviewReady: ReadonlySet<string>;
  // Session ids whose Delete command has left this client but has not yet
  // disappeared from the authoritative list. Rows stay visible, disabled, and
  // busy until the sessions broadcast drops them or the acknowledgement times out.
  deletingSessionIds: ReadonlySet<string>;
  // Where the rendered session list came from (docs/offline-first-sync.md).
  // `replica` is the last list the Hub sent to this device, painted before the
  // socket answers; `live` once the Hub broadcasts; `none` while nothing is known.
  sessionsSource: "none" | "replica" | "live";
  /** What the latest live list says about `n-` sessions: `pending` until their
   *  service listed them once, `partial` while a later list lacks its answer. */
  joinedList: "pending" | "partial" | "complete";
  // When the replica list was recorded, while `sessionsSource` is `replica`.
  replicaSyncedAt?: number;
  // session_id → transcript provenance: drives the cached caption and guards
  // a stale replica tail against a restarted transcript epoch.
  transcriptSources: Map<string, TranscriptSource>;
}

export interface SidebarUnavailable {
  readonly folders: boolean;
  readonly order: boolean;
}

export interface TranscriptSource {
  readonly source: "replica" | "live";
  readonly syncedAt: number;
  readonly syncState?: "syncing" | "retrying" | "failed";
}

export interface SessionHydration {
  promise: Promise<void>;
  controller: AbortController;
}

export const SESSION_HYDRATION_RETRY_DELAYS_MS = [750, 2_000] as const;

/** Why the product socket is being abandoned. Only an explicit sign-out forgets
 * the local replica: an expired sign-in or a changed dataset keeps what this
 * device painted until the user decides (docs/offline-first-sync.md). */
export type AbandonReason = "sign_out" | "auth_lost" | "dataset_changed";

// --- Liveness watchdog (half-open detection) --------------------------------
// A WebSocket can go HALF-OPEN — TCP still "connected" but no data flows and
// `onclose` NEVER fires — which is common on mobile/5G (NAT drops, radio
// handoffs, app suspend). The socket then silently stops delivering updates and
// the UI freezes at the last-seen state (e.g. a status stuck mid-turn → a
// spinner that never resolves). The daemon sends an app-level heartbeat
// (Outbound::Ping) on a fixed interval, so on a HEALTHY socket some message
// always arrives within it; prolonged silence means the socket is dead. We
// track the last-message time and, if it goes stale, replace it immediately →
// fresh snapshot (self-healing the frozen state without waiting for a mobile
// browser's close-handshake timeout).
export const STALE_MS = 60_000;

export const FOREGROUND_STALE_MS = 30_000;

export const FOREGROUND_RECOVERY_COALESCE_MS = 1_000;

export const LIVENESS_CHECK_MS = 15_000;

export const FOREGROUND_PROBE_MS = 8_000;

export const NETWORK_ACTION_TIMEOUT_MS = 10_000;

// --- Server-synced queue + drafts -------------------------------------------
//
// The daemon is authoritative: it sends the full queue + drafts for a session in
// a `queues` broadcast (on connect and after every change), and every mutation
// is a command the store sends back. There is NO local persistence, drain, or
// serialization here anymore — those moved server-side so all terminals stay in
// sync (see src/core.rs). Build the ACP content blocks for a staged message
// exactly as a prompt would carry them (empty ⇒ plain text).
export function contentOf(text: string, attachments: readonly Attachment[]): ContentBlock[] {
  return buildContentBlocks(text, attachments) ?? [];
}

export function sameQueuedContent(
  left: QueuedMessage,
  right: QueuedMessage,
): boolean {
  return left.text === right.text &&
    JSON.stringify(contentOf(left.text, left.attachments)) ===
      JSON.stringify(contentOf(right.text, right.attachments));
}

export const INACTIVE_HISTORY_TAIL = 800;

export const INACTIVE_HISTORY_HIGH_WATER = 1_000;

// The open transcript used to grow forever between page reloads. Keep a smaller
// recent window once a following reader crosses this batched high-water mark.
// The complete log remains in SQLite and `loadOlder` pages it back on demand.
export const ACTIVE_HISTORY_TAIL = 120;

export const ACTIVE_HISTORY_HIGH_WATER = 200;

export const ACTIVE_HISTORY_RENDER_ROWS = 48;

// Schedule the next reconnect after `delay` ms (the backoff `conn.connectionLost`
// computed off the consecutive-failure count). One pending attempt at a time.
export const PRODUCT_AUTH_LOST_EVENT = "cowboy:product-auth-lost";

export type MeHandshake = "reconnect" | "logout" | "keep";

// --- Optimistic sends (local, never synced) ---------------------------------
// Show a staged/sent item INSTANTLY, reconciled away by cmid when the daemon
// echoes it. Drafts + queue optimism lives in the per-session queue sync clients
// (`qClient`); chat sends (submit-when-idle) in the `optimisticMessages` overlay
// (the transcript isn't a small-value sync state). Both share the timer/status
// machinery below.

// Native remote image prompts can take 30–33s to produce an authoritative echo.
// Check an unconfirmed send early, but keep a bounded minute for slow transport
// and provider echo. A deadline still means unconfirmed, never proven lost.
export const SEND_TIMEOUT_MS = SENDING_STALL_MS;

export const SEND_CHECK_MS = 10_000;

export const DELIVERY_RECHECK_MS = 20_000;

export function newCmid(): string {
  return `c-${newUuid()}`;
}

export const titleMutators = {
  rename: (m: TitleMap, a: { session_id: string; title: string }): TitleMap => ({ ...m, [a.session_id]: a.title }),
} satisfies Mutators<TitleMap>;

export const orderMutators = {
  // Absolute set: the arbiter's reorder is a full new ordering.
  reorder: (_m: OrderList, a: { order: OrderList }): OrderList => a.order,
} satisfies Mutators<OrderList>;

export interface SyncEntry {
  applyPatch: (version: number, value: unknown, confirmed: string[], resync: boolean) => void;
  reject: (id: string, message: string) => boolean;
  resend: () => void;
  hydrate: () => Promise<void>;
  flush: () => Promise<void>;
  dispose: () => Promise<void>;
}

/** Unsent or held rows one session still owes (sessions drawer badge). */
export interface SessionObligations {
  readonly pending: number;
  readonly held: number;
}

export const NO_OBLIGATIONS: SessionObligations = { pending: 0, held: 0 };

/** Held rows grouped by session, with one key naming the whole set. */
export interface HeldDeliverySummary {
  readonly key: string;
  readonly sessions: readonly { readonly id: string; readonly ids: readonly string[] }[];
}

export const EMPTY_MOBILE_REVIEW_STATE: MobileReviewState = {
  mode: "git",
  tabs: [],
  progress: {},
  positions: {},
};

export type MobileReviewMutation = keyof typeof mobileReviewMutators & string;

// --- Sessions Trash (docs/sessions-folders.md#trash) ------------------------
// Trash, restore and permanent deletion are Controller commands, not
// optimistic sync: a working session refuses the whole request, so the UI
// waits for the authoritative `sessions` + `"folders"` broadcast.

export interface TrashSelection {
  readonly sessions?: readonly string[];
  readonly folders?: readonly string[];
}

// --- Queue + drafts optimistic sync (per session) ----------------------------
// Each session's queue+drafts is a sync state "queue:<sid>". The daemon is the
// arbiter; the client applies ADDs and local-first moves instantly, then
// rebases onto the latest server list and reconciles by cmid / source id.
// pending/sending/failed STATUS is local presentation, kept in `qStatus`
// (keyed by cmid) and merged at commit — never in the synced value.

export type QValue = QueueValue<QueuedMessage>;

export const qMut = {
  addDraft: (v: QValue, a: { row: QueuedMessage }): QValue => queueMutators.addDraft(v, a),
  scheduleDraft: (v: QValue, a: { row: QueuedMessage }): QValue =>
    queueMutators.scheduleDraft(v, a),
  rescheduleDraft: (v: QValue, a: { id: string; row: QueuedMessage }): QValue =>
    queueMutators.rescheduleDraft(v, a),
  editDraft: (v: QValue, a: { id: string; sourceCmid?: string; row: QueuedMessage }): QValue =>
    queueMutators.editDraft(v, a),
  editQueue: (v: QValue, a: { id: string; row: QueuedMessage }): QValue =>
    queueMutators.editQueue(v, a),
  removeDraft: (v: QValue, a: { id: string }): QValue =>
    queueMutators.removeDraft(v, a),
  removeQueue: (v: QValue, a: { id: string }): QValue =>
    queueMutators.removeQueue(v, a),
  unscheduleDraft: (v: QValue, a: { id: string; row: QueuedMessage }): QValue =>
    queueMutators.unscheduleDraft(v, a),
  addQueue: (v: QValue, a: { row: QueuedMessage }): QValue => queueMutators.addQueue(v, a),
  submitPrompt: (v: QValue, a: { row: QueuedMessage }): QValue =>
    queueMutators.submitPrompt(v, a),
  forceQueue: (v: QValue, a: { row: QueuedMessage }): QValue => queueMutators.forceQueue(v, a),
  frontQueue: (v: QValue, a: { row: QueuedMessage }): QValue => queueMutators.frontQueue(v, a),
  activateDraft: (v: QValue, a: DraftActivation<QueuedMessage>): QValue =>
    queueMutators.activateDraft(v, a),
  sendQueued: (v: QValue, a: QueuedSendArgs<QueuedMessage>): QValue =>
    queueMutators.sendQueued(v, a),
  forceQueued: (v: QValue, a: QueuedSendArgs<QueuedMessage>): QValue =>
    queueMutators.forceQueued(v, a),
  returnQueuedToDraft: (v: QValue, a: { id: string; row: QueuedMessage }): QValue =>
    queueMutators.returnQueuedToDraft(v, a),
} satisfies Mutators<QValue>;

export const SILENT_QUEUE_MUTATORS = new Set([
  "editDraft",
  "editQueue",
  "rescheduleDraft",
  "removeDraft",
  "removeQueue",
  "unscheduleDraft",
]);

export const CHAT_CREATION_MUTATORS = new Set(["submitPrompt", "addQueue", "frontQueue", "forceQueue"]);

export interface SyncHandle<T, M extends Mutators<T>> {
  base(): T;
  view(): T;
  ready(): boolean;
  pending(): number;
  mutate<K extends keyof M & string>(name: K, args: ArgsOf<T, M, K>): void;
}
