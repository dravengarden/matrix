import {
  decodeAnswer,
  Refusal,
  type T_Answer,
  type T_Command,
  type T_Message,
  type T_Queue,
} from "./contract.generated.ts";

function problem(error: string): T_Answer | Refusal {
  return decodeAnswer({ tag: "error", error });
}
const charsError = "invalid_argument: chars must be an integer 1..=4000";

interface Slice {
  readonly text: string;
  readonly range: { readonly offset: number; readonly next: number | null; readonly total: number };
}

function windowOf(text: string, start: number, count: number, implicit: boolean): Slice | string {
  if (start < 0 || start > 4294967295)
    return "invalid_argument: offset must be an integer 0..=4294967295";
  if (count <= 0) return charsError;
  const scalars = Array.from(text);
  const total = scalars.length;
  if (implicit && total > count) return "text_window_required";
  const offset = Math.min(total, start);
  const end = offset + Math.min(count, 4000);
  return {
    text: scalars.slice(offset, end).join(""),
    range: { offset, next: end < total ? end : null, total },
  };
}

function item(
  message: T_Message,
  offset: number,
  count: number,
  implicit: boolean,
): string | Readonly<Record<string, unknown>> {
  const value =
    message.text !== ""
      ? message.text
      : message.content
          .flatMap((block) => (typeof block.text === "string" ? [block.text] : []))
          .join("\n");
  const page = windowOf(value, offset, count, implicit);
  if (typeof page === "string") return page;
  return {
    id: message.id,
    text: page.text,
    attachments: message.content.filter((block) => block.type !== "text").length,
    ...(message.schedule === undefined ? {} : { scheduled_at_ms: message.schedule.fire_at_ms }),
    range: page.range,
  };
}

function queue({ args, messages }: T_Queue): T_Answer | Refusal {
  const limit = args.limit ?? 20;
  if (limit < 0 || limit > 100)
    return problem("invalid_argument: limit must be an integer 0..=100");
  if (limit === 0) return problem("invalid_argument: limit must be 1..=100");
  let start = 0;
  if (args.after !== undefined) {
    if (args.after === null || !/^[A-Za-z0-9._-]{1,128}$/.test(args.after))
      return problem("invalid_argument: after must be an id string");
    start = messages.findIndex((message) => message.id === args.after) + 1;
    if (start === 0)
      return problem(
        "invalid_cursor: after message id not found in current queue/drafts; restart without after",
      );
  }
  if ((args.limit ?? null) === null && messages.length - start > limit)
    return problem("page_required");
  const count = args.chars ?? 400;
  if (count < 1) return problem(charsError);
  const value = new Array<Readonly<Record<string, unknown>>>();
  for (const message of messages.slice(start, start + limit)) {
    const row = item(message, 0, count, (args.chars ?? null) === null);
    if (typeof row === "string") return problem(row);
    value.push(row);
  }
  return decodeAnswer({ tag: "queue", value });
}

export function view(command: T_Command): T_Answer | Refusal {
  const [input] = command.facts;
  if (input === undefined) return new Refusal();
  if (input.tag === "queue") return queue(input);
  const { offset, chars } = input.args;
  const implicit = (offset ?? chars ?? null) === null;
  if (input.tag === "message") {
    const value = item(input.message, offset ?? 0, chars ?? 1000, implicit);
    return typeof value === "string" ? problem(value) : decodeAnswer({ tag: "message", value });
  }
  const { body, attachments, ...metadata } = input.document;
  if (input.tag === "heading") return decodeAnswer({ tag: "heading", value: metadata });
  const page = windowOf(body, offset ?? 0, chars ?? 1000, implicit);
  if (typeof page === "string") return problem(page);
  return decodeAnswer({
    tag: "document",
    value: { ...metadata, body: page.text, attachments, range: page.range },
  });
}

// document_view removes attachments and sometimes body from serde_json's
// insertion-ordered map. Each removal swaps in the last optional field.
export function wire(answer: T_Answer): unknown {
  if (answer.tag !== "heading" && answer.tag !== "document") return answer;
  const order = [
    "id",
    "kind",
    "title",
    "parent_id",
    "body",
    "attachments",
    "revision",
    "body_revision",
    "metadata_revision",
    "updated_at_ms",
    "deleted",
  ];
  if (answer.value.trashed_at_ms !== undefined) order.push("trashed_at_ms");
  if (answer.value.source_session_id !== undefined) order.push("source_session_id");
  function swapOut(index: number): void {
    const last = order.pop();
    if (last !== undefined) order[index] = last;
  }
  swapOut(5);
  if (answer.tag === "heading") swapOut(4);
  else order.push("attachments", "range");
  const fields = new Map<string, unknown>(Object.entries(answer.value));
  return { tag: answer.tag, value: Object.fromEntries(order.map((key) => [key, fields.get(key)])) };
}
