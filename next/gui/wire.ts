// The part of the present GUI's own message format that this adapter speaks.
// It stays inside the page. No server ever sends or receives it.
import { record } from "../crates/service/contract.generated.ts";

export type Json = Readonly<Record<string, unknown>>;

export interface Frame {
  /** One number line per session, over all of its workers. */
  readonly position: number;
  /** The accepted prompt behind this frame, by the operation ID of its sender. */
  readonly prompt?: string;
  /** Exact text the worker sent. */
  readonly frame: string;
}
export interface Page {
  readonly events: readonly Frame[];
  readonly first: number;
  readonly last: number;
}

export type Envelope = {
  readonly session_id: string;
  readonly seq: number;
  readonly cmid?: string;
} & (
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
    }
  | { readonly kind: "turn_end"; readonly stop_reason: string; readonly usage?: unknown }
);

// Worker metadata. The present server also keeps these out of a conversation.
const hidden: ReadonlySet<string> = new Set([
  "cowboy_delivery_capabilities",
  "cowboy_background_tasks",
  "cowboy_steering_result",
  "cowboy_worker_task_report",
  "cowboy_native_cycle",
  "cowboy_uncertain_effect",
  "cowboy_cache_request_observed",
]);

export type Shown =
  | { readonly tag: "envelope"; readonly envelope: Envelope }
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

/** One stored worker frame becomes at most one message for the GUI. */
export function shown(session: string, stored: Frame): Shown {
  const raw: unknown = JSON.parse(stored.frame);
  if (!record(raw) || !record(raw["frame"]) || !record(raw["frame"]["event"])) return nothing;
  const event = raw["frame"]["event"];
  const base = { session_id: session, seq: stored.position };
  switch (event["event"]) {
    case "update": {
      const update = event["update"];
      if (!record(update) || hidden.has(text(update["sessionUpdate"]))) return nothing;
      const cmid = stored.prompt === undefined ? {} : { cmid: stored.prompt };
      return { tag: "envelope", envelope: { ...base, ...cmid, kind: "update", update } };
    }
    case "permission_request":
      return {
        tag: "envelope",
        envelope: {
          ...base,
          kind: "permission_request",
          request_id: text(event["request_id"]),
          tool_call: event["tool_call"],
          options: event["options"],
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
          option_id: typeof option === "string" ? option : null,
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
          ...(event["usage"] === undefined ? {} : { usage: event["usage"] }),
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
