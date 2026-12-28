// Changes to waiting prompts. One command per change, never repeated: after an
// unclear answer only its receipt is looked up. The service replaces a text and
// starts a prompt in one order, so exactly one text is ever sent.
import type { T_Draft, T_DraftMark, T_RecordPage } from "../crates/service/contract.generated.ts";
import { LATER } from "./held.ts";
import type { Service } from "./service.ts";
import type { Json } from "./wire.ts";

export type Edit =
  | { readonly kind: "withdraw"; readonly prompt: string }
  | { readonly kind: "replace"; readonly prompt: string; readonly text: string }
  | {
      readonly kind: "reorder";
      readonly expected: readonly string[];
      readonly prompts: readonly string[];
    }
  /** Goes before every other one, also while the queue is paused. */
  | { readonly kind: "send_now"; readonly prompt: string }
  | { readonly kind: "clear"; readonly expected: readonly string[] }
  | { readonly kind: "pause"; readonly paused: boolean }
  /** The prompt leaves the queue and is a draft in one step. */
  | { readonly kind: "to_draft"; readonly prompt: string }
  | DraftEdit
  | { readonly kind: "check"; readonly operation: string };
/** Names the draft as this page shows it. Attachments always stay with it. */
export type DraftEdit =
  | { readonly kind: "save_draft"; readonly draft: T_DraftMark; readonly text: string }
  | { readonly kind: "drop_draft"; readonly draft: T_DraftMark }
  | {
      readonly kind: "send_draft";
      readonly draft: T_DraftMark;
      readonly text: string;
      readonly front?: true;
    };
export interface Edited {
  readonly state: "done" | "refused" | "unclear";
  readonly reason?: string;
  readonly operation?: string;
}

const refused = (reason: string): Edited => ({ state: "refused", reason });
const unclear = (operation: string): Edited => ({
  state: "unclear",
  operation,
  reason: "Not confirmed. Check before you change it again.",
});

/** The offer on the row: the whole editable order, absent when the service has none. */
export function queueOffer(record: T_RecordPage | undefined): Json {
  if (record?.queue === undefined) return {};
  const { prompts } = record.queue;
  const waiting = new Set<string>(prompts);
  return {
    next_queue: {
      prompts,
      fixed: record.items
        .filter((item) => item.origin !== undefined && waiting.has(item.prompt))
        .map((item) => item.prompt),
    },
  };
}

/** Receipts come in the order they were written. Show the order they run in. */
export function inOrder<T extends { readonly prompt: string }>(
  items: readonly T[],
  record: T_RecordPage,
): readonly T[] {
  const place = new Map<string, number>(record.queue?.prompts.map((id, at) => [id, at]));
  return items.toSorted((a, b) => (place.get(a.prompt) ?? -1) - (place.get(b.prompt) ?? -1));
}

/** The waiting prompts a change counts on. */
function named(edit: Exclude<Edit, DraftEdit | { kind: "check" }>): readonly string[] {
  switch (edit.kind) {
    case "pause":
      return [];
    case "clear":
      return edit.expected;
    case "reorder":
      return edit.prompts;
    case "withdraw":
    case "replace":
    case "send_now":
    case "to_draft":
      return [edit.prompt];
  }
}

function request(edit: Exclude<Edit, { kind: "check" }>, drafts: readonly T_Draft[]): Json {
  const { kind, ...rest } = edit;
  switch (edit.kind) {
    case "to_draft":
      return { tag: "withdraw", prompt: edit.prompt, to_draft: true };
    case "save_draft":
    case "send_draft": {
      const { content } = drafts.find((row) => row.id === edit.draft.id) ?? {};
      return {
        ...rest,
        tag: kind === "save_draft" ? kind : "prompt",
        ...(content === undefined ? {} : { content }),
      };
    }
    case "drop_draft":
    case "pause":
    case "clear":
    case "reorder":
    case "withdraw":
    case "replace":
    case "send_now":
      return { tag: kind, ...rest };
  }
}
const STORED: readonly string[] = ["pause", "save_draft", "drop_draft"];
const isDraft = (edit: Edit): edit is DraftEdit => "draft" in edit;

export async function editQueue(
  service: Service,
  session: string,
  record: T_RecordPage | undefined,
  edit: Edit,
  drafts: readonly T_Draft[] = [],
  operation: string = "c-" + crypto.randomUUID(),
  beforeWrite?: () => void,
): Promise<Edited> {
  if (edit.kind === "check") return check(service, session, edit.operation);
  if (isDraft(edit)) {
    if (!drafts.some(({ id, revision }) => id === edit.draft.id && revision === edit.draft.revision))
      return refused("This draft was changed, sent or deleted on another device.");
  } else {
    const waiting: readonly string[] | undefined = record?.queue?.prompts;
    if (waiting === undefined) return refused(LATER);
    const prompts = named(edit);
    if (prompts.some((prompt) => !waiting.includes(prompt)))
      return refused("This message is already on its way. Nothing was changed.");
  }
  if (edit.kind === "replace") {
    if (edit.text.trim() === "") return refused("Write a text or withdraw the message.");
    if (Array.from(edit.text).length > 8192)
      return refused("Shorten the text to 8192 characters or fewer. Nothing was changed.");
  }
  beforeWrite?.();
  const answer = await service.command({ operation, session, ...request(edit, drafts) });
  if (answer.tag === "refused") return refused(plain(answer.reason));
  // The door refused the sign-in before it read the command.
  if (answer.tag === "signed_out") return refused("Sign in again. Nothing was changed.");
  return answer.tag === "ok" &&
    answer.response.tag === (STORED.includes(edit.kind) ? "stored" : "accepted") &&
    answer.response.operation === operation &&
    answer.response.session === session
    ? { state: "done" }
    : unclear(operation);
}

async function check(service: Service, session: string, operation: string): Promise<Edited> {
  const lookup = () => service.command({ tag: "lookup", operation, session });
  let answer = await lookup();
  if (answer.tag === "refused" && answer.reason === "never accepted") {
    // The first lookup can overtake the write. Check its receipt again,
    // without repeating the change or treating a cut as a second refusal.
    await new Promise(resolve => setTimeout(resolve, 10_000));
    answer = await lookup();
    if (answer.tag === "refused" && answer.reason === "never accepted")
      return refused("The change did not arrive. Nothing was changed.");
  }
  return answer.tag === "ok" &&
    answer.response.tag === "lookup_result" &&
    answer.response.not_written === undefined &&
    answer.response.operation === operation &&
    answer.response.record.summary.session === session
    ? { state: "done" }
    : unclear(operation);
}

function plain(reason: string): string {
  if (reason.includes("already dispatched"))
    return "This message is already on its way. Nothing was changed.";
  if (reason.includes("on another device"))
    return "This draft was changed, sent or deleted on another device. Nothing was changed.";
  return reason.includes("queue changed")
    ? "The queue has changed meanwhile. Nothing was changed."
    : reason;
}
