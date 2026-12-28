import type { SessionMeta } from "./protocol";

/** Changes to waiting prompts of the new Matrix. The service decides each one
 * whole or not at all, so exactly one text of a prompt is ever sent. */
export type QueueEdit =
  | { readonly kind: "withdraw"; readonly prompt: string }
  | { readonly kind: "replace"; readonly prompt: string; readonly text: string }
  | { readonly kind: "reorder"; readonly expected: readonly string[]; readonly prompts: readonly string[] }
  /** Goes before every other one, also while the queue is paused. */
  | { readonly kind: "send_now"; readonly prompt: string }
  | { readonly kind: "clear"; readonly expected: readonly string[] }
  | { readonly kind: "pause"; readonly paused: boolean }
  /** The prompt leaves the queue and is a draft in one step. */
  | { readonly kind: "to_draft"; readonly prompt: string }
  /** Each names the state of the draft this device shows. Attachments stay with it. */
  | { readonly kind: "save_draft"; readonly draft: DraftMark; readonly text: string }
  | { readonly kind: "drop_draft"; readonly draft: DraftMark }
  | { readonly kind: "send_draft"; readonly draft: DraftMark; readonly text: string; readonly front?: true }
  /** Looks an unclear change up. It never sends the change again. */
  | { readonly kind: "check"; readonly operation: string };
export interface DraftMark {
  readonly id: string;
  readonly revision: number;
}
export interface QueueResult {
  readonly state: "done" | "refused" | "unclear";
  readonly reason?: string;
  readonly operation?: string;
}
export type QueueEditor = (session: string, edit: QueueEdit) => Promise<QueueResult>;
export type QueueOffer = NonNullable<SessionMeta["next_queue"]>;

export function queueEditor(): QueueEditor | undefined {
  return (globalThis as { matrixQueue?: QueueEditor }).matrixQueue;
}

const LEAVING = "This message is already on its way";
/** Why one row of an editable queue cannot be changed. */
export function rowFixed(
  offer: QueueOffer | undefined,
  prompt: string,
  change: "text" | "order",
): string | undefined {
  if (!offer) return undefined;
  if (!offer.prompts.includes(prompt)) return LEAVING;
  return change === "text" && offer.fixed.includes(prompt)
    ? "The text of a call notice cannot be changed"
    : undefined;
}

/** The complete order with one prompt moved a place, or null at the edge. */
export function movedOrder(
  prompts: readonly string[],
  prompt: string,
  step: -1 | 1,
): readonly string[] | null {
  const from = prompts.indexOf(prompt);
  const to = from + step;
  if (from < 0 || to < 0 || to >= prompts.length) return null;
  const next = [...prompts];
  next.splice(to, 0, ...next.splice(from, 1));
  return next;
}

/** One open edit per session. It outlives its row: a prompt can be sent while
 * the person still types, and the typed text must then stay readable. */
export interface OpenEdit {
  readonly prompt: string;
  /** Set when a draft is changed. The prompt is its ID then. */
  readonly draft?: DraftMark;
  readonly text: string;
  readonly busy: boolean;
  readonly note?: string;
  /** Set while the outcome is unclear. Only looking it up is offered then. */
  readonly operation?: string;
}
const edits = new Map<string, OpenEdit>();
const listeners = new Set<() => void>();

export function openEdit(session: string): OpenEdit | undefined {
  return edits.get(session);
}
export function setOpenEdit(session: string, edit: OpenEdit | undefined): void {
  if (edit) edits.set(session, edit);
  else edits.delete(session);
  for (const listener of listeners) listener();
}
export function subscribeOpenEdit(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

/** Saves the open edit, or looks up the one whose answer was lost. */
export async function saveOpenEdit(session: string, run: QueueEditor): Promise<void> {
  const edit = edits.get(session);
  if (!edit || edit.busy || !edit.text.trim()) return;
  const { prompt, draft, text, operation } = edit;
  setOpenEdit(session, { ...edit, busy: true });
  const result = await run(
    session,
    operation
      ? { kind: "check", operation }
      : draft
        ? { kind: "save_draft", draft, text }
        : { kind: "replace", prompt, text },
  ).catch((): QueueResult => ({ state: "unclear", ...(operation ? { operation } : {}) }));
  if (result.state === "done") return setOpenEdit(session, undefined);
  const unclear = result.state === "unclear" ? (result.operation ?? operation) : undefined;
  setOpenEdit(session, {
    prompt,
    ...(draft ? { draft } : {}),
    text,
    busy: false,
    note: result.reason ?? "Not confirmed. Check before you change it again.",
    ...(unclear ? { operation: unclear } : {}),
  });
}
