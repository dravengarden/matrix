// Fixes what the person knew when they pressed Send, before the store waits
// for anything. pressedCore writes it into the same durable row as the text.
import * as queue from "./src/store/queueActions";
import { rt } from "./src/store/state";
import { newCmid } from "./src/store/types";
import { shownLedger } from "./shownLedger";

export * from "./src/store/queueActions";

export interface Press {
  readonly held?: true;
  readonly pause_mark: string;
  readonly own_holds?: readonly string[];
  /** The service state the conversation on the screen came from. A text for a
   *  conversation that nobody can place waits for a decision. */
  readonly ledger?: string;
}
interface Waiting {
  readonly session: string;
  readonly send?: string;
  readonly draft?: string;
  readonly press: Press;
  taken?: boolean;
}
const waiting = new Set<Waiting>();
/** The text that follows a confirmed pause in the same step of the page. */
let paused: { readonly session: string; readonly press: Press } | undefined;

/** The adapter answers for its own sessions only. */
function now(session: string): Press | undefined {
  const ask: unknown = Reflect.get(globalThis, "matrixPress");
  const press = typeof ask === "function" ? ask(session) as Press | undefined : undefined;
  if (!press) return;
  const { ledger: line, ...rest } = press;
  // A row without a mark came with the answer to an action on this line.
  const row = rt.rawSessions.find(it => it.id === session) as { matrix_ledger?: string } | undefined;
  const ledger = shownLedger(session, row?.matrix_ledger ?? line, rt.state.transcriptSources.get(session)?.source,
    (rt.state.timelines.get(session)?.length ?? 0) > 0);
  return { ...rest, ...(ledger ? { ledger } : {}) };
}
function take(session: string): Press | undefined {
  if (paused?.session !== session) return now(session);
  const { press } = paused;
  paused = undefined;
  return press;
}

async function during<T>(session: string, what: { send?: string; draft?: string }, run: () => Promise<T>): Promise<T> {
  const press = take(session);
  if (!press) return run();
  const row: Waiting = { session, ...what, press };
  waiting.add(row);
  try {
    return await run();
  } finally {
    waiting.delete(row);
  }
}

/** The press behind one durable row. A send that no wrapper saw is pressed now. */
export function pressOf(session: string, id: string, draft?: string): Press | undefined {
  const rows = [...waiting].filter(row => row.session === session);
  // A draft with a built-in skill is saved again and can get another ID.
  const row = rows.find(it => it.send === id) ??
    (draft === undefined ? undefined
      : rows.find(it => it.draft === draft) ?? rows.find(it => it.send === undefined && !it.taken));
  if (!row) return now(session);
  if (row.draft !== undefined) row.taken = true;
  return row.press;
}

export const submitPrompt: typeof queue.submitPrompt = (session, text, attachments, cmid = newCmid()) =>
  during(session, { send: cmid }, () => queue.submitPrompt(session, text, attachments, cmid));
export const frontPrompt: typeof queue.frontPrompt = (session, text, attachments, cmid = newCmid()) =>
  during(session, { send: cmid }, () => queue.frontPrompt(session, text, attachments, cmid));
export const wrapUpPrompt: typeof queue.wrapUpPrompt = (session, text, attachments, target, cmid = newCmid()) =>
  during(session, { send: cmid }, () => queue.wrapUpPrompt(session, text, attachments, target, cmid));
export const activateDraft: typeof queue.activateDraft = (session, id, options) =>
  during(session, { draft: id }, () => queue.activateDraft(session, id, options));
/** One press for all of them, also for the ones that leave much later. */
export const activateAllDrafts: typeof queue.activateAllDrafts = (session) =>
  during(session, {}, () => queue.activateAllDrafts(session));

export const pauseQueueConfirmed: typeof queue.pauseQueueConfirmed = async (session) => {
  const press = now(session);
  await queue.pauseQueueConfirmed(session);
  if (!press) return;
  // The caller sends its text as soon as this returns. Nothing pressed later
  // can take the place of that text.
  const own = { session, press: { ...press, held: true as const } };
  paused = own;
  setTimeout(() => { if (paused === own) paused = undefined; });
};
