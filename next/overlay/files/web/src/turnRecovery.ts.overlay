// Recovering the turn after a transport failure.
//
// A Provider whose response stream dies mid-answer leaves a specific state: the
// ACP worker and its native session are alive (the plugin's error rule said
// `keep_worker_alive`, which the controller transports by keeping the session
// out of `crashed`), the work already done is real, and the conversation can be
// continued by sending one more message. Matrix deliberately does not resend the
// original prompt — tools have already run, and a replay could run them twice
// (docs/claude-stream-recovery.md).
//
// So the recovery is a CONTINUATION, and until now the reader had to type it by
// hand every time. This module owns the two things that were implicit in that
// hand-typed "continue": what the agent is told, and when offering it is honest.

import { CONTEXT_FULL_COPY, LENGTH_LIMIT_COPY, prettifyCrashDetail } from "./crashDetail";
import type { Status } from "./protocol";

/**
 * What the reader would have typed, except it also states the one fact the
 * agent cannot know: the interruption was the transport, not a decision — and
 * therefore what is unsafe to assume about half-finished work.
 */
export const TURN_CONTINUATION_PROMPT =
  "The previous response was cut off by a transport error, not by me. " +
  "Pick up where it stopped: do not redo work that already completed, and " +
  "before re-running any command with side effects, check whether it already " +
  "took effect.";

/**
 * Whether continuing is a real offer. A failed turn only leaves a continuable
 * session when the worker survived it; `crashed`/`exited` sessions need a
 * restart, and offering a button that silently queues a message into a dead
 * session would be a lie.
 */
export function canContinueFailedTurn(status: Status): boolean {
  // `running` is the idle-but-alive state a kept-alive worker lands in, and
  // `busy` means a turn is already in flight (the continuation queues behind
  // it, which is what the reader wants). `starting` is still booting, and
  // `exited`/`crashed`/`interrupted` have no worker to continue.
  return status === "running" || status === "busy";
}

/** A limit of the model ended the turn, not the transport. Continuing with the
 *  words above would be false, and a full conversation would only fail again. */
export function needsAnotherStep(detail: string | null): boolean {
  if (detail === null) return false;
  const text = prettifyCrashDetail(detail);
  return text === LENGTH_LIMIT_COPY || text === CONTEXT_FULL_COPY;
}

/** Fields for the one telemetry event this surface emits. The point is to turn
 *  "it happens now and then" into a number: which provider, which error class,
 *  how often. Keep it to the classified shape — never the raw detail, which can
 *  quote file contents from the interrupted turn. */
export function turnFailureTelemetry(
  provider: string,
  errorKind: string | null,
): Record<string, string> {
  return {
    provider,
    error_kind: errorKind ?? "unclassified",
  };
}

/** The worker's prefix for a prompt that never reached the agent because the
 *  configuration it waited for failed (src/acp_prompt_finish.rs). Nothing ran,
 *  so a transport continuation would be a lie; the message itself goes back. */
const BLOCKED_PROMPT_PREFIX = "prompt blocked:";

export function isBlockedPrompt(detail: string | null): boolean {
  return detail?.startsWith(BLOCKED_PROMPT_PREFIX) === true;
}

export const BLOCKED_PROMPT_HINT = "This message was not sent.";

/** The proxy's closed prefix of a prompt the agent refused before running it
 *  (Antigravity: images while its `ask_question` awaits an answer). */
const REFUSED_INPUT_PREFIX = "antigravity_prompt_rejected:";
/** The codes the Controller recognises (`PROMPT_REJECTION_CODES`). */
const REFUSED_INPUT_CODES: ReadonlySet<string> = new Set(["image_answer"]);

/** What the reader does next after refused input: only a text reply unblocks
 *  the agent, which takes the next message as its answer; then Back to Prompt
 *  returns the refused message, images included (refusedMessage.ts). */
export const REFUSED_INPUT_HINT =
  "Answer the agent's question in text first, then use Back to Prompt to " +
  "send this message again.";

function plainObject(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

/** Whether a failed turn's detail is input the agent refused before running
 *  it: the proxy's complete, self-consistent result, checked as the
 *  Controller checks it (`account_controls::is_prompt_rejection`): the code
 *  repeated in `cowboy.prompt_rejected`, no violation or possible effect, and
 *  `not_dispatched` evidence with its barrier, one prompt receipt and no
 *  dispatch, success, retry or refusal. The transport continuation must never
 *  be offered there: the agent would read it as the answer to its question. */
export function isRefusedInput(detail: string | null): boolean {
  if (detail == null || !detail.startsWith(REFUSED_INPUT_PREFIX)) return false;
  const split = detail.indexOf(": ");
  if (split < 0) return false;
  const code = detail.slice(REFUSED_INPUT_PREFIX.length, split);
  let data: unknown;
  try {
    data = JSON.parse(detail.slice(split + 2));
  } catch {
    return false;
  }
  if (!plainObject(data) || !plainObject(data.cowboy)) return false;
  const cowboy = data.cowboy;
  const backend = cowboy.antigravity_backend;
  return (
    REFUSED_INPUT_CODES.has(code) &&
    cowboy.prompt_rejected === code &&
    cowboy.policy_violation === undefined &&
    cowboy.uncertain_effect === undefined &&
    plainObject(backend) &&
    backend.class === "not_dispatched" &&
    backend.dispatches === 0 &&
    backend.successes === 0 &&
    backend.transient === 0 &&
    Array.isArray(backend.refusals) &&
    backend.refusals.length === 0
  );
}

/** The proxy's closed prefix of a non-refusal backend step failure that
 *  terminated `agy`'s executor while keeping the worker alive. */
const STEP_FAILED_PREFIX = "antigravity_step_failed:";

const NON_RECOVERABLE_STEP_STATUSES = new Set([
  "CANCELLED",
  "PERMISSION_DENIED",
  "UNAUTHENTICATED",
]);
const NON_RECOVERABLE_STEP_CODES = new Set([401, 403, 499]);

/** Whether a failed turn's detail is a proven recoverable live-worker step
 *  failure: the provider kept the worker alive (and on a remote Machine the
 *  Controller projected `crashed` only to hold the queue), so offering
 *  Continue in the status bar is honest and reuses the live worker. */
export function isRecoverableLiveTurnFailure(detail: string | null): boolean {
  if (detail == null || !detail.startsWith(STEP_FAILED_PREFIX)) return false;
  const split = detail.indexOf(": ");
  if (split < 0) return false;
  const code = detail.slice(STEP_FAILED_PREFIX.length, split);
  if (!/^[a-z0-9_.-]{1,128}$/i.test(code)) return false;
  let data: unknown;
  try {
    data = JSON.parse(detail.slice(split + 2));
  } catch {
    return false;
  }
  if (!plainObject(data) || data.errorKind !== "provider_step_failed") return false;
  if (!plainObject(data.cowboy)) return false;
  const cowboy = data.cowboy;
  const backend = cowboy.antigravity_backend;
  const failure = cowboy.antigravity_step_failure;
  if (
    cowboy.policy_violation !== undefined ||
    cowboy.uncertain_effect !== undefined ||
    !plainObject(backend) ||
    backend.class !== "ok" ||
    !plainObject(failure)
  ) {
    return false;
  }
  const statusOk =
    failure.status === undefined ||
    failure.status === null ||
    (typeof failure.status === "string" &&
      /^[A-Z_]{1,64}$/.test(failure.status) &&
      !NON_RECOVERABLE_STEP_STATUSES.has(failure.status));
  const codeOk =
    failure.code === undefined ||
    failure.code === null ||
    (typeof failure.code === "number" &&
      Number.isInteger(failure.code) &&
      failure.code >= 100 &&
      failure.code <= 599 &&
      !NON_RECOVERABLE_STEP_CODES.has(failure.code));
  const hasOne =
    (failure.status !== undefined && failure.status !== null) ||
    (failure.code !== undefined && failure.code !== null);
  return statusOk && codeOk && hasOne;
}
