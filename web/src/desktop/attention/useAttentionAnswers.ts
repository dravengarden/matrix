import { useEffect, useLayoutEffect, useRef, useSyncExternalStore } from "react";
import { callApprovalDecisions, currentCallApproval } from "../../callApproval";
import {
  canonicalTimeline,
  currentSessions,
  frontPrompt,
  submitPrompt,
  getSyncStatus,
  notify,
  send,
  subscribe,
} from "../../store";
import { joinedSession } from "../../joinedSession";
import { useServices } from "../../services";
import { rt, sessionHydrations } from "../../store/state";
import {
  type AttentionRequest,
  callRevision,
  permissionsForOwner,
  sessionAttentionCount,
  sessionCanWait,
} from "./attentionRequests";
import { answerPresentedCall } from "./attentionCallService";
import { type AttentionAnswers, createAttentionAnswers } from "./attentionAnswers";

interface Options {
  readonly requests: readonly AttentionRequest[];
  readonly onConfirmed?: ((request: AttentionRequest) => void) | undefined;
  readonly onAbandoned?: ((request: AttentionRequest) => void) | undefined;
  /** Explicit standalone request components (also used in the isolated
   * fixture harnesses). The real stage always validates against live state. */
  readonly standalone?: boolean | undefined;
}

/** Last-moment validation before a send, rather than trusting the active
 * Session or the closure of a previously registered leader choice. */
function stillCurrent(request: AttentionRequest): boolean {
  const sessionId = request.owner.sessionId;
  const session = currentSessions().find((row) => row.id === sessionId);
  if (!session || !sessionCanWait(session)) return false;
  if (request.kind === "call") {
    const current = currentCallApproval(sessionId);
    return !!current && callRevision(current) === callRevision(request.approval);
  }
  if (request.kind === "unavailable") return false;
  const timeline = canonicalTimeline(sessionId) ?? [];
  const pending = permissionsForOwner(request.owner, timeline);
  if (request.source === "watch") {
    // Watch-only questions carry exact option ids but no sequence. If the
    // child tail contains a request, use its sequence-bound presentation
    // instead of an independently refreshed watch copy.
    return (
      getSyncStatus().phase === "live" &&
      pending.every((row) => row.identity !== request.identity) &&
      !timeline.some(
        (row) =>
          (row.kind === "permission_request" || row.kind === "permission_resolved") &&
          row.request_id === request.item.requestId,
      )
    );
  }
  if (request.summaryAuthoritative && pending.length > sessionAttentionCount(session)) return false;
  return pending.some((row) => row.key === request.key);
}

export function useAttentionAnswers(options: Options): AttentionAnswers {
  const services = useServices();
  const latest = useRef({ options, services });
  latest.current = { options, services };
  const ref = useRef<AttentionAnswers | null>(null);
  if (!ref.current) {
    ref.current = createAttentionAnswers({
      now: () => latest.current.services.clock.now(),
      isCurrent: (request) => {
        const current = latest.current.options;
        return (
          current.requests.some((row) => row.key === request.key) &&
          (current.standalone || stillCurrent(request))
        );
      },
      timeline: canonicalTimeline,
      sendPermission: (request, optionId) => {
        const id = request.owner.sessionId;
        // Don't retry an unsent answer into a reconnecting/rehydrating tail.
        // The canonical request identity is rechecked before every attempt.
        if (
          !latest.current.options.standalone &&
          (!rt.state.connected || sessionHydrations.has(id))
        )
          return false;
        return send({
          type: "permission",
          session_id: id,
          request_id: request.item.requestId,
          option_id: optionId,
        });
      },
      answerCall: (request, decision) => {
        if (!callApprovalDecisions(request.approval).includes(decision))
          return Promise.resolve(false);
        return answerPresentedCall(request, decision);
      },
      sendCourse: (sessionId, text, capture) =>
        joinedSession(sessionId) ? submitPrompt(sessionId, text, [], capture) : frontPrompt(sessionId, text),
      confirmed: (request) => latest.current.options.onConfirmed?.(request),
      abandoned: (request) => latest.current.options.onAbandoned?.(request),
      failedCourse: () =>
        notify(
          "Decline confirmed, but the follow-up was not confirmed. Check the session's queue before retrying.",
          "error",
        ),
    });
  }
  const answers = ref.current;
  useLayoutEffect(() => {
    answers.reconcile(false);
    answers.retain(options.requests);
  }, [answers, options.requests]);
  useEffect(() => {
    answers.resume();
    const release = options.standalone ? () => {} : subscribe(() => answers.reconcile(false));
    // The same acknowledgement/retry intervals as PermissionOverlay, but
    // independent of which surface is currently drawing the request.
    let timer: ReturnType<typeof setInterval> | undefined;
    const syncTimer = () => {
      if (answers.hasPermissions() && timer === undefined)
        timer = globalThis.setInterval(() => answers.reconcile(), 1_000);
      else if (!answers.hasPermissions() && timer !== undefined) {
        globalThis.clearInterval(timer);
        timer = undefined;
      }
    };
    const releaseTimer = answers.subscribe(syncTimer);
    syncTimer();
    return () => {
      release();
      releaseTimer();
      globalThis.clearInterval(timer);
      answers.dispose();
    };
  }, [answers, options.standalone]);
  return answers;
}

export function useAttentionAnswerStatus(answers: AttentionAnswers, key: string) {
  return useSyncExternalStore(
    answers.subscribe,
    () => answers.get(key),
    () => answers.get(key),
  );
}
