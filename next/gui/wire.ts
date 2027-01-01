import { documentCard } from "./documents.ts";
import { decisionId, questionFields, QuestionReceipts } from "./questions.ts";
// The part of the present GUI's own message format that this adapter speaks.
// It stays inside the page. No server ever sends or receives it.
import {
  array,
  record,
  type T_Entry,
  type T_Event,
  type T_Transcript,
} from "../crates/service/contract.generated.ts";

export type Json = Readonly<Record<string, unknown>>;

export type Frame = T_Event;
export type Page = T_Transcript;

export type Envelope = {
  readonly session_id: string;
  readonly seq: number;
  readonly cmid?: string;
} & (
  | { readonly kind: "lifecycle"; readonly status: string; readonly detail: string | null }
  | { readonly kind: "update"; readonly update: Json }
  | {
      readonly kind: "permission_request";
      readonly request_id: string;
      readonly tool_call: unknown;
      readonly options: unknown;
    }
  | {
      readonly kind: "permission_resolved";
      readonly request_id: string;
      readonly option_id: string | null;
      readonly answer?: string;
    }
  | { readonly kind: "turn_end"; readonly stop_reason: string; readonly usage?: unknown }
);

const GONE = "the agent's process was gone when its Machine came back";

// Worker metadata. The present server also keeps these out of a conversation.
const hidden: ReadonlySet<string> = new Set([
  "cowboy_delivery_capabilities",
  "cowboy_background_tasks",
  "cowboy_steering_result",
  "cowboy_worker_task_report",
  "cowboy_subagent_event",
  "cowboy_native_cycle",
  "cowboy_uncertain_effect",
  "cowboy_cache_request_observed",
]);

export type Shown =
  | { readonly tag: "envelope"; readonly envelope: Envelope; readonly notice?: string }
  | { readonly tag: "error"; readonly message: string }
  | { readonly tag: "options"; readonly options: unknown }
  | {
      readonly tag: "context";
      readonly used: number;
      readonly size: number;
      readonly raw: unknown;
      readonly at: number;
    }
  | { readonly tag: "nothing" };

const nothing: Shown = { tag: "nothing" };
const text = (raw: unknown): string => (typeof raw === "string" ? raw : "");
const count = (raw: unknown): number =>
  typeof raw === "number" && Number.isSafeInteger(raw) ? raw : 0;

export interface Notice {
  readonly entry: T_Entry;
  readonly href: string | undefined;
}

// Render the service's fixed notice, never the worker's echo or child output.
// A closed widget gives the existing notice renderer a link and no actions.
function noticeUpdate(id: string, { entry, href }: Notice): Json {
  const title = "Call notice";
  const warning = entry.text.includes("unclear") || entry.text.includes("a person must look");
  return {
    sessionUpdate: "notice",
    title,
    description: entry.text,
    severity: warning ? "warning" : "info",
    ...(href === undefined
      ? {}
      : {
          _cowboy: {
            widget: {
              widgetId: "call-notice:" + id,
              stateVersion: 1,
              closed: true,
              document: {
                schema: "cowboy.widget/1",
                title,
                summary: entry.text,
                root: { type: "link", label: "Open child session", to: { kind: "url", url: href } },
              },
            },
          },
        }),
  };
}

/** One stored worker frame becomes at most one message for the GUI. `peer`:
 *  its prompt came from another session, not from the owner. */
export function shown(session: string, stored: Frame, notice?: Notice, peer = false): Shown {
  const raw: unknown = JSON.parse(stored.frame);
  if (
    !record(raw) ||
    raw["type"] !== "runtime" ||
    !record(raw["frame"]) ||
    raw["frame"]["type"] !== "worker_event" ||
    raw["frame"]["session_id"] !== session ||
    !record(raw["frame"]["event"])
  )
    throw new Error("Invalid worker frame for this session.");
  const event = raw["frame"]["event"];
  const base = { session_id: session, seq: stored.position };
  switch (event["event"]) {
    case "presentation": {
      const pin = stored.card;
      if (pin?.presentation == null || pin.session !== session || pin.first !== stored.position ||
          pin.last !== pin.first || !/^n-pin-[a-z0-9]+$/u.test(pin.id)) return nothing;
      const update = {
        sessionUpdate: "notice",
        title: pin.title,
        severity: "info",
        _cowboy: { doc_card: documentCard(pin) },
      };
      return { tag: "envelope", envelope: { ...base, kind: "update", update } };
    }
    // src/remote_runtime.rs applies Ready and Draining as Running, and
    // TurnStarted as Busy. Status details belong to the lifecycle envelope.
    case "ready":
    case "turn_started":
    case "status": {
      const state =
        event["event"] === "ready"
          ? "running"
          : event["event"] === "turn_started"
            ? "busy"
            : text(event["state"]);
      const detail = event["detail"];
      // The service wrote this end itself: the turn went with its Machine.
      const status = state === "draining" ? "running"
        : state === "crashed" && typeof detail === "string" && detail.startsWith(GONE) ? "interrupted" : state;
      if (!["starting", "running", "busy", "exited", "crashed", "interrupted"].includes(status)) return nothing;
      return {
        tag: "envelope",
        envelope: {
          ...base,
          kind: "lifecycle",
          status,
          detail: typeof detail === "string" ? detail : null,
        },
      };
    }
    case "error":
    case "command_rejected":
      return { tag: "error", message: text(event["message"]) };
    case "update": return showUpdate(event,base,stored,notice,peer);
    case "permission_request":
      return {
        tag: "envelope",
        envelope: {
          ...base,
          kind: "permission_request",
          request_id: text(event["request_id"]),
          ...questionFields(event["tool_call"], event["options"]),
        },
      };
    case "permission_resolved": {
      const option = event["option_id"];
      return {
        tag: "envelope",
        envelope: {
          ...base,
          kind: "permission_resolved",
          request_id: text(event["request_id"]),
          option_id: typeof option === "string" ? decisionId(option) : "rejected (cancelled)",
          ...(option === "accept" && stored.answer !== undefined ? { answer: stored.answer } : {}),
        },
      };
    }
    case "turn_ended":
      return {
        tag: "envelope",
        envelope: {
          ...base,
          kind: "turn_end",
          stop_reason: text(event["stop_reason"]),
          ...(event["usage"] == null ? {} : { usage: event["usage"] }),
        },
      };
    case "config_options":
      return { tag: "options", options: event["options"] };
    case "context_usage":
      return {
        tag: "context",
        used: count(event["used"]),
        size: count(event["size"]),
        raw: event["raw"],
        at: count(event["observed_at_ms"]),
      };
    default:
      return nothing;
  }
}

// Same phase and answer rules as the Store's transcript projection.
// Suppression never changes a session position. A new request may reuse an
// old worker's ID. Repeated terminal states can carry new exit evidence.
export class Projection {
  readonly questions: QuestionReceipts = new QuestionReceipts();
  copy(): Projection {
    const other = new Projection();
    other.#phase = this.#phase;
    for (const id of this.#notices) other.#notices.add(id);
    for (const id of this.#answered) other.#answered.add(id);
    return other;
  }
  #phase: Extract<Envelope, { kind: "lifecycle" }> | undefined;
  readonly #answered = new Set<string>();
  readonly #notices = new Set<string>();
  keep(event: Envelope, notice?: string): boolean {
    if (notice !== undefined) {
      if (this.#notices.has(notice)) return false;
      this.#notices.add(notice);
    }
    switch (event.kind) {
      case "lifecycle":
        if (
          event.status !== "exited" &&
          event.status !== "crashed" &&
          this.#phase?.status === event.status &&
          this.#phase.detail === event.detail
        )
          return false;
        this.#phase = event;
        break;
      case "turn_end":
        this.#phase = undefined;
        break;
      case "permission_request":
        this.#answered.delete(event.request_id);
        break;
      case "permission_resolved":
        if (this.#answered.has(event.request_id)) return false;
        this.#answered.add(event.request_id);
        break;
      case "update":
        break;
    }
    return true;
  }
}

// A backward page can start with a repeat of an earlier phase or answer.
// Look up only the last relevant edge for each ambiguous ID. A request or
// turn end inside the page already provides a boundary.
export function edgeKey(event: Envelope): string | undefined {
  switch (event.kind) {
    case "permission_request":
    case "permission_resolved":
      return "q:" + event.request_id;
    case "turn_end":
    case "lifecycle":
      return "phase";
    case "update":
      return undefined;
  }
}

export function priorEdges(rows: readonly Envelope[]): Set<string> {
  const seen = new Set<string>();
  const missing = new Set<string>();
  for (const row of rows) {
    const key = edgeKey(row);
    if (key === undefined || seen.has(key)) continue;
    seen.add(key);
    if (
      row.kind === "permission_resolved" ||
      (row.kind === "lifecycle" && row.status !== "exited" && row.status !== "crashed" && row.status !== "interrupted")
    )
      missing.add(key);
  }
  return missing;
}

function showUpdate(event:Json,base:{session_id:string;seq:number},stored:Frame,notice:Notice|undefined,peer:boolean):Shown{
  const rawUpdate = event["update"];
  if (!record(rawUpdate) || hidden.has(text(rawUpdate["sessionUpdate"]))) return nothing;
  if (
    rawUpdate["sessionUpdate"] === "user_message_chunk" &&
    notice?.entry.origin !== undefined &&
    stored.prompt === notice.entry.prompt
  ) {
    const id = notice.entry.origin.call;
    return {
      tag: "envelope",
      notice: id,
      envelope: { ...base, kind: "update", update: noticeUpdate(id, notice) },
    };
  }
  // ACP v2 sends a complete checklist, including an empty list to
  // clear it. The original page reads ACP v1 plan entries directly.
  const plan = rawUpdate["plan"];
  if (rawUpdate["sessionUpdate"] === "plan_update" && record(plan) && plan["type"] === "items") {
    const entries = plan["entries"];
    if (!array(entries) || !entries.every((entry) =>
      record(entry) && typeof entry["content"] === "string" &&
      typeof entry["status"] === "string" && typeof entry["priority"] === "string"
    )) return nothing;
    return {
      tag: "envelope",
      envelope: { ...base, kind: "update", update: { sessionUpdate: "plan", entries } },
    };
  }
  const update = { ...rawUpdate };
  if (update["sessionUpdate"] === "cowboy_subagent") update["observedSeq"] = stored.position;
  // Store transcript/projection.rs strips Controller-only document
  // cards and stamps user echoes from the dispatch, never the worker.
  // The old reader accepts several spellings of a document notice.
  if (update["sessionUpdate"] === "_cowboy.doc_card") return nothing;
  delete update["_cowboy.doc_card"];
  if (update["kind"] === "_cowboy.doc_card") delete update["kind"];
  const own = update["_cowboy"];
  if (record(own)) {
    const cleaned = { ...own };
    delete cleaned["doc_card"];
    if (cleaned["kind"] === "_cowboy.doc_card") delete cleaned["kind"];
    update["_cowboy"] = cleaned;
  }
  const origin = update["promptOrigin"];
  if (
    update["sessionUpdate"] !== "user_message_chunk" ||
    (record(origin) && origin["actor"] === "agent")
  )
    return { tag: "envelope", envelope: { ...base, kind: "update", update } };
  if (stored.prompt === undefined) {
    update["promptOrigin"] = { actor: "cowboy", source: "unverified_worker" };
    update["autoResumed"] = true;
    return { tag: "envelope", envelope: { ...base, kind: "update", update } };
  }
  if (peer) {
    update["promptOrigin"] = { actor: "cowboy", source: "agent_message" };
    update["autoResumed"] = true;
  } else {
    update["promptOrigin"] = { actor: "human", source: "composer" };
    delete update["autoResumed"];
  }
  return {
    tag: "envelope",
    envelope: { ...base, cmid: stored.prompt, kind: "update", update },
  };
}
