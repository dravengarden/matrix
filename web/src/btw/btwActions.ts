import { joinedSession } from "../joinedSession";
import { clearSide, restoreSide, sendSide, sideCaps } from "./liveSide";
import { requestPickSession } from "../sessionPickRequest";
import { forkAvailability, promoteBtwSession } from "../sessionFork";
import { send } from "../store";
import { rt } from "../store/state";
import { type BtwState, forgetBtw, getBtw, patchBtw, showBtw } from "./btwStore";

function capsOf(id: string) {
  return joinedSession(id) ? sideCaps(id) : rt.state.sessionsById.get(id)?.btw;
}
export const BTW_UNSUPPORTED = "Side questions do not work in this session.";
export const BTW_OPEN = "cowboy:open-btw";

export function openBtw(id: string, focusInput = false) {
  if (capsOf(id)?.supported !== true) return;
  globalThis.dispatchEvent?.(new CustomEvent(BTW_OPEN, { detail: id }));
  showBtw(id, focusInput);
  if (joinedSession(id)) restoreSide(id);
}

export function askBtw(id: string, text: string) {
  const state = getBtw(id);
  const caps = capsOf(id);
  const question = text.trim();
  if (!state || caps?.supported !== true || !question || state.activeRequest || state.promoting)
    return false;
  if (state.exchanges.length && !caps.multi_turn) {
    patchBtw(id, { error: "Only one question at a time here. Clear it to ask another." });
    return false;
  }
  deliverBtw(id, state, question);
  patchBtw(id, { draft: "" });
  return true;
}

/** Sends a failed question again. Only a person's tap calls this. */
export function retryBtw(id: string) {
  const state = getBtw(id);
  if (
    !state?.failed ||
    state.failed.message === BTW_UNSUPPORTED ||
    state.activeRequest ||
    state.promoting
  )
    return;
  if (capsOf(id)?.supported !== true) return;
  deliverBtw(id, state, state.failed.question);
}

function deliverBtw(id: string, state: BtwState, question: string) {
  const requestId = crypto.randomUUID();
  if (joinedSession(id)) return sendSide(id, state.conversationId, requestId, question);
  const sent = send({
    type: "btw_ask",
    session_id: id,
    request_id: requestId,
    conversation_id: state.conversationId,
    question,
    history: state.exchanges,
  });
  patchBtw(
    id,
    sent
      ? {
          failed: null,
          error: null,
          activeRequest: { requestId, question, status: "Thinking…", streamingText: "" },
        }
      : { failed: { question, message: "Matrix is offline. The question was not sent." } },
  );
}

export function cancelBtw(id: string) {
  const state = getBtw(id);
  const caps = capsOf(id);
  if (!state?.activeRequest || caps?.supported !== true || !caps.cancel) return;
  if (
    !send({
      type: "btw_cancel",
      session_id: id,
      conversation_id: state.conversationId,
      request_id: state.activeRequest.requestId,
    })
  )
    patchBtw(id, { error: "Matrix is offline. The question is still running." });
}

export function discardBtw(id: string) {
  const state = getBtw(id);
  if (!state || state.promoting) return;
  if (joinedSession(id)) clearSide(id);
  else send({ type: "btw_discard", session_id: id, conversation_id: state.conversationId });
  forgetBtw(id);
}

export async function promoteBtw(
  id: string,
  promote = promoteBtwSession,
  pick = requestPickSession,
) {
  const state = getBtw(id);
  const session = rt.state.sessionsById.get(id);
  if (
    !state?.exchanges.length ||
    state.activeRequest ||
    state.promoting ||
    session?.btw?.supported !== true ||
    !forkAvailability(session, rt.state.machines)
  )
    return;
  patchBtw(id, { promoting: true, error: null });
  try {
    const receipt = await promote(id, { exchanges: state.exchanges });
    if (getBtw(id)?.conversationId !== state.conversationId) return;
    forgetBtw(id);
    pick(receipt.session_id);
  } catch (error) {
    if (getBtw(id)?.conversationId === state.conversationId)
      patchBtw(id, {
        promoting: false,
        error: error instanceof Error ? error.message : "The fork could not be created.",
      });
  }
}

export function isBtwCommand(id: string, text: string) {
  return /^\/btw(?:\s|$)/u.test(text.trimStart()) && capsOf(id)?.supported === true;
}

// Both submission boundaries consume the command synchronously, before any
// queue confirmation, slash escaping, delivery records or main-turn effects.
export function interceptBtw(id: string, text: string, attached: boolean, clear: () => void) {
  if (!isBtwCommand(id, text)) return false;
  const question = text.trimStart().slice("/btw".length).trim();
  openBtw(id, !question);
  if (attached)
    patchBtw(id, { error: "Side questions are text only. Remove the attachments first." });
  else if (!question || askBtw(id, question)) clear();
  else if (getBtw(id)?.activeRequest)
    patchBtw(id, { error: "Wait for the current answer before sending another question." });
  return true;
}
