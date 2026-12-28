import { courseKey, trackCourse } from "../../courseDraft";
import { newCmid } from "../../store/types";
import type { CallApprovalDecision } from "../../callApproval";
import {
  PERMISSION_CONFIRM_TIMEOUT_MS,
  PERMISSION_RESEND_INTERVAL_MS,
  type PermissionResponsePhase,
  permissionResponseNotice,
} from "../../permissionResponse";
import type { Envelope } from "../../protocol";
import type { AttentionRequest, CallAttention, PermissionAttention } from "./attentionRequests";
import { permissionOutcome, permissionReceipt } from "./permissionReceipt";

export interface AnswerStatus {
  readonly busyId: string | null;
  readonly notice: string | null;
  readonly noticeTone: "error" | "warning";
}

export const EMPTY_ANSWER: AnswerStatus = { busyId: null, notice: null, noticeTone: "warning" };

type Answerable = PermissionAttention | CallAttention;

interface PermissionAttempt {
  request: PermissionAttention;
  optionId: string;
  course?: string | undefined;
  phase: PermissionResponsePhase;
  lastTryAt: number;
  afterSeq: number;
}

export interface AttentionAnswerPorts {
  now: () => number;
  isCurrent: (request: Answerable) => boolean;
  timeline: (sessionId: string) => readonly Envelope[] | undefined;
  sendPermission: (request: PermissionAttention, optionId: string) => boolean;
  answerCall: (request: CallAttention, decision: CallApprovalDecision) => Promise<boolean>;
  /** Queue the user's explicit follow-up for this exact session. Called only
   * after a confirmed decline; never borrow the current Prompt target. */
  sendCourse: (sessionId: string, text: string, capture?: string) => Promise<void>;
  confirmed: (request: Answerable) => void;
  abandoned?: ((request: Answerable) => void) | undefined;
  failedCourse: (sessionId: string, text: string, error: unknown) => void;
}

function failedAnswerStatus(error: unknown): AnswerStatus {
  return {
    busyId: null,
    notice: error instanceof Error ? error.message : "Could not answer",
    noticeTone: "error",
  };
}

function permissionAttemptStatus(attempt: PermissionAttempt): AnswerStatus {
  return {
    busyId:
      attempt.phase === "stalled" ? null : permissionOutcome(attempt.request, attempt.optionId),
    notice: permissionResponseNotice(attempt.phase),
    noticeTone: attempt.phase === "unsent" ? "error" : "warning",
  };
}

interface ReconcileEffects {
  complete: (request: PermissionAttention, course?: string) => Promise<void>;
  publish: (key: string, status: AnswerStatus) => void;
  deliver: (attempt: PermissionAttempt) => void;
  showPermission: (attempt: PermissionAttempt) => void;
}

function reconcilePermissionAttempts(
  permissions: Map<string, PermissionAttempt>,
  ports: AttentionAnswerPorts,
  { complete, publish, deliver, showPermission }: ReconcileEffects,
  retry: boolean,
): void {
  for (const [key, attempt] of permissions) {
    const { request, phase, lastTryAt } = attempt;
    const receipt = permissionReceipt(
      request,
      attempt.optionId,
      ports.timeline(request.owner.sessionId),
      attempt.afterSeq,
    );
    if (receipt !== "unconfirmed") {
      permissions.delete(key);
      if (receipt === "confirmed" && phase !== "unsent") {
        void complete(request, attempt.course);
      } else {
        publish(key, EMPTY_ANSWER);
        ports.abandoned?.(request);
      }
      continue;
    }
    if (!ports.isCurrent(request)) {
      // The live attention count can drop a frame before the actual
      // PermissionResolved echo reaches this projection. Keep a sent
      // attempt for its confirmation window, but never retry it against
      // missing or superseded presentation data.
      if (phase === "sent" && ports.now() - lastTryAt < PERMISSION_CONFIRM_TIMEOUT_MS) continue;
      permissions.delete(key);
      publish(key, EMPTY_ANSWER);
      ports.abandoned?.(request);
      continue;
    }
    const elapsed = ports.now() - lastTryAt;
    if (retry && phase === "unsent" && elapsed >= PERMISSION_RESEND_INTERVAL_MS) deliver(attempt);
    if (phase === "sent" && elapsed >= PERMISSION_CONFIRM_TIMEOUT_MS) {
      attempt.phase = "stalled";
      showPermission(attempt);
    }
  }
}

/** Window-local answer state, independent of Peek/dock remounts. All actions
 * bind the request that was actually presented, and a confirmation is the
 * wire echo (permission) or a successful presented-set response (call). */
export function createAttentionAnswers(ports: AttentionAnswerPorts) {
  const statuses = new Map<string, AnswerStatus>();
  const permissions = new Map<string, PermissionAttempt>();
  const calls = new Set<string>();
  const finishing = new Set<string>();
  const listeners = new Set<() => void>();
  let active = true;

  const publish = (key: string, status: AnswerStatus): void => {
    statuses.set(key, status);
    for (const listener of listeners) listener();
  };

  const complete = async (request: Answerable, course?: string): Promise<void> => {
    finishing.add(request.key);
    try {
      if (course) {
        await ports.sendCourse(request.owner.sessionId, course, captureCourse(request, course));
      }
      if (active) ports.confirmed(request);
    } catch (error) {
      // The decline already landed. Do not retry it (or the follow-up) as a
      // second answer, and do not navigate away from an unresolved send.
      ports.failedCourse(request.owner.sessionId, course ?? "", error);
      if (active) ports.abandoned?.(request);
    } finally {
      finishing.delete(request.key);
      if (active) publish(request.key, EMPTY_ANSWER);
    }
  };

  const showPermission = (attempt: PermissionAttempt) =>
    publish(attempt.request.key, permissionAttemptStatus(attempt));

  function deliver(attempt: PermissionAttempt): void {
    attempt.lastTryAt = ports.now();
    attempt.phase = ports.sendPermission(attempt.request, attempt.optionId) ? "sent" : "unsent";
    showPermission(attempt);
  }

  function answerPermission(request: PermissionAttention, optionId: string, course?: string): void {
    if (
      !active ||
      statuses.get(request.key)?.busyId ||
      finishing.has(request.key) ||
      !ports.isCurrent(request)
    )
      return;
    const previous = permissions.get(request.key);
    // A delayed echo may already have resolved the previous attempt.
    if (
      previous &&
      permissionReceipt(
        request,
        previous.optionId,
        ports.timeline(request.owner.sessionId),
        previous.afterSeq,
      ) !== "unconfirmed"
    )
      return;
    const afterSeq =
      request.source === "timeline"
        ? request.item.seq
        : (ports.timeline(request.owner.sessionId)?.at(-1)?.seq ?? -1);
    const attempt: PermissionAttempt = {
      request,
      optionId,
      course,
      afterSeq,
      phase: "unsent",
      lastTryAt: ports.now(),
    };
    permissions.set(request.key, attempt);
    deliver(attempt);
  }

  function reconcile(retry = true): void {
    if (active)
      reconcilePermissionAttempts(
        permissions,
        ports,
        { complete, publish, deliver, showPermission },
        retry,
      );
  }

  function answerCall(
    request: CallAttention,
    decision: CallApprovalDecision,
    course?: string,
  ): void {
    if (!active || calls.has(request.key) || !ports.isCurrent(request)) return;
    calls.add(request.key);
    publish(request.key, { ...EMPTY_ANSWER, busyId: decision });
    void (async () => {
      try {
        const ok = await ports.answerCall(request, decision);
        if (ok && active) await complete(request, course);
        else if (active) {
          publish(request.key, EMPTY_ANSWER);
          ports.abandoned?.(request);
        }
      } catch (error) {
        if (active) {
          publish(request.key, failedAnswerStatus(error));
          if (!ports.isCurrent(request)) ports.abandoned?.(request);
        }
      } finally {
        calls.delete(request.key);
      }
    })();
  }

  return {
    get: (key: string): AnswerStatus => statuses.get(key) ?? EMPTY_ANSWER,
    subscribe(listener: () => void): () => void {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
    answerPermission,
    answerCall,
    reconcile,
    /** Keep only live UI statuses; in-flight answers may outlive a card. */
    retain(requests: readonly AttentionRequest[]): void {
      const keys = new Set(requests.map((request) => request.key));
      for (const key of statuses.keys()) {
        if (!keys.has(key) && !permissions.has(key) && !calls.has(key) && !finishing.has(key))
          statuses.delete(key);
      }
    },
    hasAttempt: (key: string): boolean =>
      permissions.has(key) || calls.has(key) || finishing.has(key),
    hasPermissions: () => permissions.size > 0,
    resume: () => {
      active = true;
    },
    dispose: () => {
      active = false;
      permissions.clear();
      statuses.clear();
      calls.clear();
      finishing.clear();
    },
  };
}

export type AttentionAnswers = ReturnType<typeof createAttentionAnswers>;

function captureCourse(request: Answerable, course: string): string | undefined {
  if (request.kind !== "permission") return undefined;
  const session = request.owner.sessionId;
  const key = courseKey(session, request.item.requestId + ":" + request.item.seq);
  if (!key) return undefined;
  const capture = newCmid();
  trackCourse(session, key, course, capture);
  return capture;
}
