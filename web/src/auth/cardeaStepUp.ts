import { isFetchFailure } from "../actionErrorMessage";
import { ResponseError } from "../api/responseFailure";
import { productSessionSignal } from "../productSessionEnd";
import {
  bytesToBase64url,
  needsBrowserForCardeaPasskey,
  prepareCardeaPasskeyRequestOptions,
  serializeCardeaPasskeyAssertion,
  type SerializedCardeaPasskeyRequestOptions,
} from "./cardeaPasskey";
import { withCardeaReview } from "./cardeaReview";

type PasskeyChallenge = {
  challenge: string;
  publicKey: SerializedCardeaPasskeyRequestOptions;
};
/** Cardea v4 asks for a review in Cardea instead of a passkey here. */
type ReviewChallenge = {
  status: "step_up_required";
  protocol: "v4";
  request_id?: string;
  review_url?: string;
};
export type StepUpChallenge = PasskeyChallenge | ReviewChallenge;

type Send<T, C> = (step: unknown, challenge?: C) => Promise<T | C>;

const POLL_MS = 2_000;
/** The server forgets an undecided review after the same time. */
const REVIEW_MS = 600_000;

const isReview = (reply: object): reply is ReviewChallenge =>
  "protocol" in reply && reply.protocol === "v4" &&
  "status" in reply && reply.status === "step_up_required";

/** Send one edit and, when the server asks, confirm it with Cardea. */
export async function confirmEdit<T extends object, C extends StepUpChallenge = StepUpChallenge>(
  send: Send<T, C>,
): Promise<T> {
  const plan = await send({ action: "begin" });
  if (isReview(plan)) return confirmByReview(send, plan as C);
  if (!("publicKey" in plan)) return plan as T;
  const challenge = plan as unknown as C & PasskeyChallenge;
  if (needsBrowserForCardeaPasskey())
    throw new Error("This app cannot use your Cardea passkey. Open Matrix in a browser to confirm.");
  const credential = await navigator.credentials.get({
    publicKey: prepareCardeaPasskeyRequestOptions(challenge.publicKey),
  });
  if (!(credential instanceof PublicKeyCredential)) throw new Error("Confirmation cancelled");
  const result = await send(
    {
      action: "confirm",
      challenge: challenge.challenge,
      assertion: serializeCardeaPasskeyAssertion(credential),
    },
    challenge,
  );
  if ("publicKey" in result) throw new Error("Confirmation expired");
  return result as T;
}

async function confirmByReview<T extends object, C extends StepUpChallenge>(
  send: Send<T, C>,
  plan: C,
): Promise<T> {
  // One ID for every retry, so a lost reply never asks for a second approval.
  const intent_id = bytesToBase64url(crypto.getRandomValues(new Uint8Array(16)).buffer);
  const begin = (): Promise<T | C> => send({ action: "v4_begin", intent_id }, plan);
  const opened = await begin().catch((cause: unknown) => {
    if (noAnswer(cause)) return begin();
    throw cause;
  });
  if (!isReview(opened) || !opened.request_id || !opened.review_url)
    throw new Error("Cardea could not open this approval. Try again.");
  const step = {
    action: "v4_confirm",
    intent_id,
    approval: { request_id: opened.request_id },
  };
  return withCardeaReview(opened.review_url, async (cancelled) => {
    const deadline = Date.now() + REVIEW_MS;
    let lost = false;
    while (Date.now() < deadline) {
      await pause(cancelled);
      if (cancelled.aborted) break;
      try {
        // Not aborted by Cancel: this request may already be saving the change.
        const result = await send(step, plan);
        if (!isReview(result)) return result as T;
        lost = false;
      } catch (cause) {
        if (noAnswer(cause)) lost = true;
        else if (lost) throw uncertain(cause);
        else throw cause;
      }
    }
    if (lost) throw uncertain();
    throw new Error(cancelled.aborted ? "Confirmation cancelled" : "Confirmation expired");
  });
}

/** The request may have been handled, but its reply did not arrive. */
const noAnswer = (cause: unknown): boolean =>
  isFetchFailure(cause) ||
  (cause instanceof ResponseError && [502, 503, 504].includes(cause.status));

/** A lost reply may have been the one that saved the change. */
const uncertain = (cause?: unknown): Error =>
  new Error("The connection was lost while saving. Reload to see whether the change was saved.", {
    cause,
  });

/** Wait for the next poll; coming back to this page ends the wait early. */
function pause(cancelled: AbortSignal): Promise<void> {
  const ended = productSessionSignal();
  // oxlint-disable-next-line promise/avoid-new
  return new Promise((resolve) => {
    const finish = (): void => {
      clearTimeout(timer);
      globalThis.removeEventListener("focus", finish);
      cancelled.removeEventListener("abort", finish);
      ended.removeEventListener("abort", finish);
      resolve();
    };
    const timer = setTimeout(finish, POLL_MS);
    globalThis.addEventListener("focus", finish);
    cancelled.addEventListener("abort", finish);
    ended.addEventListener("abort", finish);
    if (cancelled.aborted || ended.aborted) finish();
  });
}
