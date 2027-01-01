import { isTruthy } from "./truth.ts";
import type { Envelope, Frame } from "./wire.ts";
import { describe, explains } from "./toolCards.ts";
import { array, record } from "../crates/service/contract.generated.ts";

// The original transcript recognises a refusal by a reject prefix. Use the
// same ID for the offered button and its receipt: Change course compares
// them before forwarding the person's text. Keep the service IDs on the wire.
export function decisionId(id: string): string {
  return id === "cancel" ? "reject and cancel" : id === "decline" ? "reject once" : id;
}

export const ANSWER_LIMIT = 8192;

// Match join/form.rs. Never expose a password input to a page whose answers
// would enter the ledger. Keep the original decline option and request ID.
export function questionFields(tool: unknown, options: unknown): { tool_call: unknown; options: unknown } {
  const unchanged = { tool_call: tool, options: array(options) ? options.map(o =>
    record(o) && typeof o["optionId"] === "string" && decisionId(o["optionId"]) !== o["optionId"]
      ? { ...o, optionId: decisionId(o["optionId"]) } : o
  ) : options };
  if (!record(tool) || !record(tool["_cowboy"])) return unchanged;
  const form = tool["_cowboy"]["elicitation"];
  if (!record(form) || form["mode"] !== "form") return unchanged;
  const schema = form["requestedSchema"];
  if (!record(schema) || !record(schema["properties"])) return unchanged;
  const properties = schema["properties"];
  for (const field of Object.values(properties)) {
    if (!record(field)) continue;
    const meta = field["_meta"];
    const codex = record(meta) ? meta["codex"] : undefined;
    if (field["format"] === "password" || (record(codex) && codex["isSecret"] === true)) {
      return {
        tool_call: { title: "Secret input is not supported here.", toolCallId: tool["toolCallId"] },
        options: array(options) ? options.filter((o) => record(o) && o["optionId"] === "decline") : [],
      };
    }
  }
  // The old form understands a schema bound. The exact JSON size, including
  // escaped characters and other answers, is still checked before submission.
  const fields = Object.entries(properties).map(([key, field]): [string,unknown] => {
    if (!record(field) || field["type"] !== "string" || isTruthy(field["enum"]) || isTruthy(field["oneOf"]) ||
        field["maxLength"] !== undefined) return [key, field];
    const limit = ANSWER_LIMIT - Array.from(JSON.stringify({ [key]: "" })).length;
    return [key, { ...field, maxLength: Math.max(0, limit) }];
  });
  const elicitation = { ...form, requestedSchema: { ...schema, properties: Object.fromEntries(fields) } };
  return { tool_call: { ...tool, _cowboy: { ...tool["_cowboy"], elicitation } }, options };
}


type Waiting = { worker: string; form: boolean; child?: string; tool?: string; completed: boolean };
type Snapshots = Map<string, ReadonlySet<string>>;

// Child tool retirement and Stop both arrive as null. The worker publishes
// the child's activity first. Match only activity observed while this exact
// question was open. Do not expose the tool's output or invent a choice
// that could confirm a person's answer.
export class QuestionReceipts {
  readonly #open = new Map<string, Waiting>();
  // Only a tool_call opens a slot. A late update cannot reopen it.
  readonly #inputs = new Map<string, unknown>();

  project(row: Envelope, stored: Frame, backwards?: Snapshots, reviewer?: string): Envelope {
    if (backwards != null) return this.#receipts(row, stored, backwards);
    if (row.kind === "turn_end" || (row.kind === "lifecycle" &&
        ["starting", "exited", "crashed", "interrupted"].includes(row.status))) this.#inputs.clear();
    const call = row.kind === "permission_request" ? row.tool_call : row.kind === "update" ? row.update : undefined;
    if (!record(call)) return this.#receipts(row, stored);
    const event = call["sessionUpdate"];
    if (row.kind !== "permission_request" && event !== "tool_call" && event !== "tool_call_update")
      return this.#receipts(row, stored);
    const raw: unknown = JSON.parse(stored.frame);
    const worker = record(raw) && record(raw["frame"]) ? raw["frame"]["worker_epoch"] : undefined;
    const id = call["toolCallId"];
    const meta = call["_cowboy"];
    const sub = record(meta) ? meta["subagent"] : undefined;
    const child = record(sub) ? sub["sessionId"] : undefined;
    const bound = typeof worker === "string" && isTruthy(worker) && typeof id === "string" && isTruthy(id) &&
      (sub === undefined || (typeof child === "string" && isTruthy(child)));
    const key = JSON.stringify([row.session_id, worker, child, id]);
    const terminal = call["status"] !== undefined && call["status"] !== "pending" && call["status"] !== "in_progress";
    if (terminal || Object.hasOwn(call, "rawInput") && !record(call["rawInput"])) this.#inputs.delete(key);
    if (row.kind === "permission_request") {
      const known = bound && !terminal ? this.#inputs.get(key) : undefined;
      // A request carrying new evidence supersedes any announcement.
      if (Object.hasOwn(call, "rawInput")) this.#inputs.delete(key);
      return this.#receipts({ ...row, tool_call: describe(call, known, reviewer) }, stored);
    }
    if (event === "tool_call") this.#inputs.delete(key);
    if (!bound || terminal || (event === "tool_call_update" && !this.#inputs.has(key)))
      return this.#receipts(row, stored);
    if (event === "tool_call" || Object.hasOwn(call, "rawInput"))
      this.#inputs.set(key, explains(call["rawInput"]) ? call["rawInput"] : undefined);
    if (this.#inputs.size > 64) for (const oldest of this.#inputs.keys()) {
      this.#inputs.delete(oldest);
      break;
    }
    return this.#receipts(row, stored);
  }

  #receipts(row: Envelope, stored: Frame, backwards?: Snapshots): Envelope {
    if (row.kind !== "permission_request" && row.kind !== "permission_resolved" &&
        !(row.kind === "update" && row.update["sessionUpdate"] === "cowboy_subagent")) return row;
    const raw: unknown = JSON.parse(stored.frame);
    const worker = record(raw) && record(raw["frame"]) ? raw["frame"]["worker_epoch"] : undefined;
    if (typeof worker !== "string" || worker === "") return row;
    if (row.kind === "update") {
      const child = row.update["sessionId"];
      const activity = row.update["activity"];
      if (typeof child !== "string" || !array(activity)) return row;
      const key = JSON.stringify([worker, child]);
      if (backwards?.has(key) === true) return row;
      const completed = new Set<string>();
      const seen = new Set<string>();
      for (const item of activity.toReversed()) {
        if (!record(item) || item["kind"] !== "tool") continue;
        const id = item["id"];
        if (typeof id !== "string" || seen.has(id)) continue;
        seen.add(id);
        if (backwards == null && ["completed","failed","cancelled"].includes(String(item["status"])))
          this.#inputs.delete(JSON.stringify([row.session_id, worker, child, id]));
        if (item["status"] === "completed") completed.add(id);
      }
      if (backwards != null) backwards.set(key, completed);
      else for (const pending of this.#open.values()) {
        if (pending.worker === worker && pending.child === child && (pending.tool != null && pending.tool !== ""))
          pending.completed = completed.has(pending.tool);
      }
    } else if (row.kind === "permission_request") {
      this.#open.delete(row.request_id);
      const call = row.tool_call;
      if (!record(call) || !record(call["_cowboy"])) return row;
      const meta = call["_cowboy"];
      const form = record(meta["elicitation"]) && meta["elicitation"]["mode"] === "form";
      const child = record(meta["subagent"]) ? meta["subagent"]["sessionId"] : undefined;
      const tool = call["toolCallId"];
      if (typeof child === "string" && child !== "" && typeof tool === "string" && tool !== "") {
        const completed = backwards?.get(JSON.stringify([worker, child]))?.has(tool) ?? false;
        this.#open.set(row.request_id, { worker, form, child, tool, completed });
      } else if (form) this.#open.set(row.request_id, { worker, form, completed: false });
    } else {
      const pending = this.#open.get(row.request_id);
      this.#open.delete(row.request_id);
      if (pending?.worker !== worker) return row;
      // ElicitationFields sends a literal decline. The desktop receipt
      // compares it verbatim, unlike the ordinary command buttons.
      if (pending.form && row.option_id === decisionId("decline")) return { ...row, option_id: "decline" };
      if (pending.completed && row.option_id === "rejected (cancelled)")
        return { ...row, option_id: "child tool completed" };
    }
    return row;
  }
}
