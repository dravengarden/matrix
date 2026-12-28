// Translate the original queue socket frames. Only service history can name a
// target. A client row in the optimistic list is not evidence of admission.
import { array, type T_Draft, type T_RecordPage } from "../crates/service/contract.generated.ts";
import type { Actions } from "./actions.ts";
import type { Edit } from "./queue.ts";
import { prepare } from "./uploads.ts";
import type { Json } from "./wire.ts";

export function queueFrame(type: unknown): boolean {
  return typeof type === "string" && [
    "edit_queued", "remove_queued", "request_send_queued", "force_push_queued",
    "queued_to_draft", "clear_queue", "reorder_queue", "activate_draft",
    "edit_draft", "remove_draft", "set_queue_editing",
  ].includes(type);
}

type Change = Exclude<Edit, { kind: "check" }>;
type Offers = Pick<Actions, "drafts" | "queueControl" | "sendFirst">;

export async function pageEdit(
  message: Json,
  history: T_RecordPage | undefined,
  drafts: readonly T_Draft[],
  offers: Offers,
): Promise<Change | undefined> {
  const type = message["type"];
  const id = message["id"];
  const text = message["text"];
  if (type === "edit_draft" || type === "remove_draft" || type === "activate_draft") {
    const source = drafts.find((item) => item.id === id);
    if (!source || !offers.drafts) return;
    const draft = { id: source.id, revision: source.revision };
    if (type === "remove_draft") return { kind: "drop_draft", draft };
    if (type === "activate_draft") {
      const front = message["front"] === true;
      if ((front && !offers.sendFirst) || message["wrap_up"] === true) return;
      return { kind: "send_draft", draft, text: source.text, ...(front ? { front } : {}) };
    }
    if (typeof text !== "string" || !(await sameParts(message, source.content))) return;
    return { kind: "save_draft", draft, text };
  }
  const expected = history?.queue?.prompts;
  if (!expected || !history) return;
  const fixed = new Set<string>(history.items.filter((item) => item.origin).map((item) => item.prompt));
  if (type === "clear_queue")
    return offers.queueControl && !expected.some((item) => fixed.has(item))
      ? { kind: "clear", expected } : undefined;
  if (type === "reorder_queue") {
    const order = message["order"];
    if (!array(order) || order.length !== expected.length || new Set(order).size !== order.length)
      return;
    const prompts: string[] = [];
    for (const [index, item] of order.entries()) {
      if (typeof item !== "string" || !expected.some((id) => id === item) ||
          (fixed.has(item) && item !== expected[index])) return;
      prompts.push(item);
    }
    return { kind: "reorder", expected, prompts };
  }
  const row = history.items.find((item) => item.prompt === id);
  if (!row || row.origin || !expected.includes(row.prompt)) return;
  const prompt = row.prompt;
  switch (type) {
    case "remove_queued": return { kind: "withdraw", prompt };
    case "queued_to_draft": return offers.drafts ? { kind: "to_draft", prompt } : undefined;
    case "request_send_queued": return offers.queueControl ? { kind: "send_now", prompt } : undefined;
    case "edit_queued":
      if (typeof text !== "string" || !(await sameParts(message, row.content))) return;
      return { kind: "replace", prompt, text };
    default: return;
  }
}

// The service replaces text in place. Never claim to have changed an attachment.
async function sameParts(message: Json, content: T_Draft["content"]): Promise<boolean> {
  const parts = await prepare(message["content"] ?? [], message["text"]).catch(() => undefined);
  return parts !== undefined && JSON.stringify(parts.map((p) => p.part)) === JSON.stringify(content ?? []);
}
