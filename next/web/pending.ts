import {
  decodeRequest,
  Refusal,
  type T_Request,
  type T_RecordPage,
} from "../crates/service/contract.generated.ts";
import { strictJson } from "../contract/strict-json.ts";

export type Write = Exclude<
  Extract<T_Request, { operation: string }>,
  { tag: "lookup" }
>;
function namespace(owner: string): string {
  if (owner === "") throw new Error("Sign in first");
  return "matrix.pending.v2." + encodeURIComponent(owner).replaceAll(".", "%2E") + ".";
}
type Local = Pick<
  Storage,
  "getItem" | "setItem" | "removeItem" | "key" | "length"
>;

export function writeRequest(raw: unknown): Write | undefined {
  const q = decodeRequest(raw);
  if (q instanceof Refusal || !("operation" in q) || q.tag === "lookup")
    return undefined;
  return q;
}

// One key per operation. A different command, including Stop, must never
// replace an unresolved prompt. Persist before the first byte can leave.
export function remember(store: Local, owner: string, q: Write): void {
  const prefix = namespace(owner);
  store.setItem(prefix + q.operation, JSON.stringify(q));
}

export function forget(store: Local, owner: string, q: Write): void {
  const prefix = namespace(owner);
  store.removeItem(prefix + q.operation);
}

export function restore(store: Local, owner: string): Write[] {
  const prefix = namespace(owner);
  const found: Write[] = [];
  for (let i = 0; i < store.length; i++) {
    const key = store.key(i);
    if (key === null || !key.startsWith(prefix)) continue;
    const raw = store.getItem(key);
    if (raw === null) continue;
    try {
      const q = writeRequest(strictJson(raw, 65536, 8));
      if (q !== undefined && key === prefix + q.operation) found.push(q);
    } catch {
      // A damaged local record cannot invalidate the rest or become a request.
    }
  }
  return found;
}

export function confirmed(record: T_RecordPage, q: Write): boolean {
  if (record.summary.session !== q.session) return false;
  switch (q.tag) {
    case "prompt":
    case "create": {
      const text = q.tag === "prompt" ? q.text : q.first;
      return (
        text !== undefined &&
        record.items.some((i) => i.prompt === q.operation && i.text === text)
      );
    }
    case "stop":
      return record.items.some(
        (i) =>
          i.prompt === q.prompt &&
          i.state.tag === "kept" &&
          i.state.reason === "stopped",
      );
    // Neither a missing approval nor an empty queue identifies this operation.
    case "approve":
    case "resume":
    case "dismiss":
    case "reevaluate":
    case "end_anyway":
    case "end_worker":
      return false;
  }
}

export function description(q: Write): string {
  switch (q.tag) {
    case "create":
      return q.provider + (q.first === undefined ? "" : "\n" + q.first);
    case "prompt":
      return q.text;
    case "stop":
      return q.prompt;
    case "approve":
      return q.request + " · " + q.option;
    case "resume":
      return "Resume queue";
    case "dismiss":
      return "Dismiss input " + q.input_id;
    case "reevaluate":
      return "Re-evaluate input " + q.input_id;
    case "end_worker":
      return "End worker. A running turn will be cancelled first.";
    case "end_anyway":
      return "End anyway. The worker may still be running. Unknown prompts will not be resent.";
  }
}

type FormFields<T> = {
  readonly [K in keyof T as K extends "operation" | "session"
    ? never
    : K]: T[K] extends number
    ? number
    : K extends "after_stop"
      ? T[K]
      : T[K] extends string
        ? K extends "tag"
          ? T[K]
          : string
        : string;
};
export type Change =
  | FormFields<
      Extract<
        T_Request,
        { tag: "stop" | "approve" | "prompt" | "resume" | "end_worker" }
      >
    >
  | (FormFields<Extract<T_Request, { tag: "create" }>> & {
      readonly session: string;
    });

export function sameAction(old: Write, q: Write): boolean {
  if (old.tag !== q.tag) return false;
  return (
    JSON.stringify({ ...old, operation: q.operation }) === JSON.stringify(q)
  );
}


const actions: Readonly<Record<Write["tag"], string>> = {
  create: "Creating the session",
  prompt: "Sending the prompt",
  approve: "Answering the question",
  stop: "Stopping the prompt",
  resume: "Resuming the session",
  dismiss: "Dismissing the input",
  reevaluate: "Checking the input",
  end_worker: "Ending the worker",
  end_anyway: "Ending the worker",
};

export function progressLabel(q: Write, busy: boolean): string {
  if (busy) return actions[q.tag] + "…";
  if (q.tag === "create") return "We couldn’t confirm that the session was created.";
  if (q.tag === "prompt") return "We couldn’t confirm that the prompt was sent.";
  return actions[q.tag] + " was not confirmed.";
}
