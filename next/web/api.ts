import { responseOf, type Reply } from "./worker.ts";
import {
  decodePromptState,
  decodeCommandAnswer,
  Refusal as ContractRefusal,
  type T_PlainPromptState,
  type T_PromptState,
  type T_StartState,
} from "../contract/contract.generated.ts";
import {
  decodeRequest,
  type T_RecordPage,
  type T_Request,
  type T_Response,
  type T_Entry,
  type T_Approve,
  Refusal,
  type T_Approval,
} from "../crates/service/contract.generated.ts";
import { strictJson } from "../contract/strict-json.ts";

// The fixture supplies delivery evidence, not a separate progress field.
export function promptState(item: T_Entry): T_PromptState {
  const state = item.state;
  switch (state.tag) {
    case "held": {
      const held = decodePromptState(state);
      if (held instanceof ContractRefusal)
        throw new Error("Missing hold reason");
      return held;
    }
    case "running":
      return "running";
    case "sending":
      return "being_sent";
    case "ended":
      return "ended_without_reply";
    case "unknown":
      return "unknown";
    case "delivered":
      return state.reply === "" ? "ended_without_reply" : "answered";
    case "kept":
      return "not_sent";
    case "waiting":
      return state.reason.tag === "unknown" ? "unknown" : "waiting";
  }
}
export const promptLabels: Readonly<Record<T_PlainPromptState, string>> = {
  waiting: "Waiting",
  being_sent: "Being sent",
  running: "Running",
  answered: "Answered",
  ended_without_reply: "Ended without a reply",
  not_sent: "Not sent",
  unknown: "Delivery unknown",
};
export const startLabels: Readonly<Record<T_StartState, string>> = {
  held: "Start held",
  waiting: "Waiting to start",
  starting: "Starting",
  ready: "Ready",
  refused: "Start refused",
  unknown: "Start unknown",
};

function scoped(summary: T_RecordPage["summary"]): boolean {
  return (
    summary.start.tag !== "unknown" ||
    summary.start.link === "/sessions/" + summary.session
  );
}
function same(page: T_RecordPage, session: string): boolean {
  return (
    page.summary.session === session &&
    scoped(page.summary) &&
    page.items.every(({ state }) => {
      const evidence = state.tag === "waiting" ? state.reason : state;
      return (
        evidence.tag !== "unknown" || evidence.link === "/sessions/" + session
      );
    }) &&
    new Set(page.items.map((i) => i.prompt)).size === page.items.length
  );
}

function matches(q: T_Request, r: T_Response): boolean {
  switch (r.tag) {
    case "error":
      return r.rule.trim() !== "" && r.field.trim() !== "";
    case "info":
      return q.tag === "info" && q.session === r.session;
    case "reply":
      return (
        q.tag === "reply" &&
        q.session === r.session &&
        q.reference === r.reference &&
        q.offset === r.offset &&
        r.text.length > 0 &&
        (r.next === 0 || r.next === q.offset + Array.from(r.text).length)
      );
    case "listing":
      return (
        q.tag === "list" &&
        r.sessions.every(scoped) &&
        new Set(r.sessions.map((s) => s.session)).size === r.sessions.length
      );
    case "record":
      return (q.tag === "history" || q.tag === "reasons") && same(r, q.session);
    case "lookup_result":
      return (
        q.tag === "lookup" &&
        q.operation === r.operation &&
        same(r.record, q.session)
      );
    // This page asks for none.
    case "drafts":
      return false;
    case "stored":
      return q.tag === "set_option" && q.session === r.session && q.operation === r.operation;
    case "accepted":
      if (
        q.tag === "set_option" ||
        q.tag === "info" ||
        q.tag === "list" ||
        q.tag === "lookup" ||
        q.tag === "history" ||
        q.tag === "reasons" ||
        q.tag === "drafts" ||
        q.tag === "reply" ||
        q.session !== r.session ||
        q.operation !== r.operation
      )
        return false;
      return q.tag === "create"
        ? r.start !== undefined &&
            (r.start.tag !== "unknown" ||
              r.start.link === "/sessions/" + q.session)
        : r.start === undefined;
  }
}

export class Refused extends Error {}
export class InProgress extends Error {}
export async function command(
  raw: unknown,
  send: (url: string, options: RequestInit) => Promise<Response> = fetch,
): Promise<Reply> {
  const request = decodeRequest(raw);
  // This fixture page has no upload capability or extended outbox.
  if (request instanceof Refusal ||
      (request.tag === "prompt" && (request.content !== undefined || Array.from(request.text).length > 8192)) ||
      (request.tag === "create" && Array.from(request.first ?? "").length > 8192))
    throw new Refused(
      "Check " +
        (request instanceof Refusal && request.field !== "" ? request.field : "the fields") +
        ". Use a valid ID and up to 8,192 characters per prompt.",
    );
  const body = JSON.stringify(request);
  const delays = [50, 150];
  for (;;) {
    const response = await send("/v1/commands", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body,
      redirect: "error",
      mode: "same-origin",
      credentials: "same-origin",
      cache: "no-store",
      signal: AbortSignal.timeout(8000),
    });
    const rawReply = strictJson(await response.text(), 4 * 1024 * 1024, 24);
    const refusalStatus = [400, 401, 403, 409, 422].includes(response.status);
    const value = responseOf(rawReply);
    if (value instanceof Refusal) {
      const answer = decodeCommandAnswer(rawReply);
      // A refusal gives a reason. Bare acceptance cannot replace a scoped receipt.
      if (
        "operation" in request &&
        request.tag !== "lookup" &&
        !(answer instanceof ContractRefusal) &&
        answer.tag === "not_accepted" &&
        (response.ok || refusalStatus)
      )
        throw new Refused(answer.reason);
      throw new Error("Unexpected service reply");
    }
    if (!matches(request, value)) throw new Error("Unexpected service reply");
    if (
      response.status === 409 &&
      (request.tag === "prompt" || request.tag === "resume") &&
      value.tag === "error" &&
      value.field === "operation" &&
      value.value === "" &&
      (value.rule === "not accepted: session busy, retry with the same operation ID" ||
        value.rule === "not accepted: session changed, retry with the same operation ID")
    ) {
      const delay = delays.shift();
      if (delay !== undefined) {
        await new Promise<void>((resolve) => setTimeout(resolve, delay));
        continue;
      }
    }
    if (
      response.status === 409 &&
      value.tag === "error" &&
      value.rule === "still in progress"
    )
      throw new InProgress(value.rule);
    if (value.tag === "error" && refusalStatus)
      throw new Refused(value.field + " · " + value.rule);
    if (!response.ok || value.tag === "error")
      throw new Error("No confirmed response");
    return value;
  }
}

export function approval(
  reason: T_Approval,
  option: T_Approve["option"],
): Omit<T_Approve, "operation" | "session"> {
  const { epoch, sequence, request } = reason;
  return { tag: "approve", epoch, sequence, request, option };
}
