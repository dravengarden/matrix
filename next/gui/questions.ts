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
  const fields = Object.entries(properties).map(([key, field]) => {
    if (!record(field) || field["type"] !== "string" || field["enum"] || field["oneOf"] ||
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
  // The input of the last tool calls, for a request that names only the call.
  readonly #inputs = new Map<string, unknown>();

  project(row: Envelope, stored: Frame, backwards?: Snapshots): Envelope {
    if (backwards) return this.#receipts(row, stored, backwards);
    const update = row.kind === "update" ? row.update : undefined;
    const call = row.kind === "permission_request" ? row.tool_call : update;
    if (!record(call)) return this.#receipts(row, stored);
    if (update !== undefined &&
        (typeof call["toolCallId"] !== "string" || !record(call["rawInput"]))) return this.#receipts(row, stored);
    const raw: unknown = JSON.parse(stored.frame);
    const worker = record(raw) && record(raw["frame"]) ? raw["frame"]["worker_epoch"] : undefined;
    const key = JSON.stringify([worker, call["toolCallId"]]);
    if (row.kind === "permission_request")
      return this.#receipts({ ...row, tool_call: describe(call, this.#inputs.get(key)) }, stored);
    // A later input counts, also when it is no longer one that can be told.
    this.#inputs.delete(key);
    if (!explains(call["rawInput"])) return this.#receipts(row, stored);
    this.#inputs.set(key, call["rawInput"]);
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
    if (typeof worker !== "string" || !worker) return row;
    if (row.kind === "update") {
      const child = row.update["sessionId"];
      const activity = row.update["activity"];
      if (typeof child !== "string" || !array(activity)) return row;
      const key = JSON.stringify([worker, child]);
      if (backwards?.has(key)) return row;
      const completed = new Set<string>();
      const seen = new Set<string>();
      for (const item of activity.toReversed()) {
        if (!record(item) || item["kind"] !== "tool") continue;
        const id = item["id"];
        if (typeof id !== "string" || seen.has(id)) continue;
        seen.add(id);
        if (item["status"] === "completed") completed.add(id);
      }
      if (backwards) backwards.set(key, completed);
      else for (const pending of this.#open.values()) {
        if (pending.worker === worker && pending.child === child && pending.tool)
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
      if (typeof child === "string" && child && typeof tool === "string" && tool) {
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
