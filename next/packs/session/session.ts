import {
  decodeAnswerPermission,
  Refusal as Invalid,
  type T_EffectClass,
} from "../../contract/contract.generated.ts";
import * as S from "./contract.generated.ts";
import { decide, type Context, type Step } from "./core.ts";
import { identity } from "./identity.ts";

interface Effect {
  readonly effect_id: string;
  readonly kind: string;
  readonly class: T_EffectClass;
  readonly payload: string;
}
export interface Change {
  readonly state: S.T_State;
  readonly reason: string;
  readonly effects: readonly Effect[];
}
export type Result = Change | S.Refusal;
function effect(
  kind: string,
  id: string,
  payload: unknown,
  policy: T_EffectClass = "never_repeat",
): Effect {
  return {
    effect_id: id,
    kind,
    class: policy,
    payload: JSON.stringify(payload),
  };
}
function change(
  raw: unknown,
  reason: string,
  effects: readonly Effect[] = [],
): Result {
  const state = S.decodeState(raw);
  return state instanceof S.Refusal ? state : { state, reason, effects };
}
const reasons: Readonly<Record<S.T_Code, string>> = {
  accepted: "Accepted.",
  duplicate: "Already recorded.",
  held: "Account is on hold.",
  spacing: "Waiting for the next permitted start.",
  brake: "Starts are paused.",
  stopped: "Stopped. Queued prompts are waiting for a person.",
  busy: "An attempt is already open.",
  limit: "Session limit reached. Review the waiting items.",
  stale: "Ignored an unrelated or late event.",
  gap: "Waiting for missing worker events.",
  uncertain: "Outcome unknown. Check the worker before continuing.",
};
function apply(s: S.T_State, r: S.T_CoreReply): Result {
  const c = r.state;
  const base = { ...s, cursor: c, reason: reasons[r.code] };
  const attempt = {
    session: s.session,
    epoch: c.epoch,
    attempt_id: c.attempt_id,
  };
  if (r.action === undefined) return change(base, base.reason);
  switch (r.action) {
    case "start_worker": {
      const payload = S.decodeStartPayload({
        ...attempt,
        provider: s.provider,
      });
      return payload instanceof S.Refusal
        ? payload
        : change({ ...base, reason: "Starting worker." }, "Start requested.", [
            effect(r.action, payload.attempt_id, payload, "lookup"),
          ]);
    }
    case "write_prompt": {
      const prompt = s.prompts.find((p) => p.submission.id === c.current);
      const payload = S.decodeWritePayload({
        ...attempt,
        prompt: prompt?.submission,
      });
      if (payload instanceof S.Refusal) return payload;
      const prompts = s.prompts.map((p) =>
        p === prompt
          ? {
              ...p,
              attempt_id: c.attempt_id,
            }
          : p,
      );
      return change({ ...base, prompts }, "Prompt submitted.", [
        effect(r.action, payload.attempt_id, payload, "lookup"),
      ]);
    }
    case "stop": {
      const payload = S.decodeStopPayload({
        ...attempt,
        attempt_id: c.stop_id,
        running: c.attempt_id,
      });
      return payload instanceof S.Refusal
        ? payload
        : change({ ...base, reason: reasons.stopped }, "Stop requested.", [
            effect("stop", payload.attempt_id, payload),
          ]);
    }
  }
}
function advance(
  ctx: Context,
  s: S.T_State,
  step: Step,
  admission?: S.T_Admission,
): Result {
  const r = decide(ctx, s, step, admission);
  if (r instanceof S.Refusal) return r;
  if (r.code === "stale" || r.code === "duplicate")
    return change(s, reasons[r.code]);
  return apply(s, r);
}
function submit(ctx: Context, s: S.T_State, prompt: S.T_Submission): Result {
  const existing = s.prompts.find((p) => p.submission.id === prompt.id);
  if (existing !== undefined)
    return change(
      s,
      existing.submission.text === prompt.text &&
        existing.submission.by === prompt.by &&
        existing.submission.notify === prompt.notify
        ? reasons.duplicate
        : "Prompt ID already used for different content.",
    );
  if (prompt.text.trim() === "") return change(s, "A prompt needs text.");
  if (s.prompts.length >= 128) return change(s, reasons.limit);
  const next = S.decodeState({
    ...s,
    prompts: [
      ...s.prompts,
      {
        submission: prompt,
      },
    ],
  });
  if (next instanceof S.Refusal) return next;
  const r = decide(ctx, next, { operation: "submit", item: prompt.id });
  if (r instanceof S.Refusal) return r;
  if (r.code !== "accepted") return change(s, reasons[r.code]);
  return apply(next, r);
}
export function create(ctx: Context, c: S.T_Create): Result {
  const initial = S.decodeState({
    session: c.session,
    provider: c.provider,
    prompts: [],
    decisions: [],
    notices: [],
    restored: false,
    reason: "Created.",
    cursor: {
      phase: "cold",
      queue: [],
      stopped: false,
      epoch: 0,
      through: 0,
      missing_until: 0,
      starts: 0,
    },
  });
  if (initial instanceof S.Refusal) return initial;
  if (c.first === undefined)
    return advance(ctx, initial, { operation: "start" }, c.admission);
  const first = submit(ctx, initial, c.first);
  if (
    first instanceof S.Refusal ||
    first.effects.length !== 0 ||
    first.state.prompts.length !== 1
  )
    return new S.Refusal();
  return advance(ctx, first.state, { operation: "start" }, c.admission);
}
function answer(s: S.T_State, c: S.T_Approve): Result {
  const d = s.decisions.find(
    (x) =>
      x.question.source.epoch === c.epoch &&
      x.question.source.sequence === c.sequence &&
      x.question.request === c.request,
  );
  if (c.by !== "person") return change(s, "Only a person can answer.");
  if (
    d === undefined ||
    d.closed ||
    d.answer_id !== undefined ||
    d.question.source.attempt_id !== s.cursor.attempt_id ||
    s.cursor.epoch !== c.epoch ||
    s.cursor.phase !== "running" ||
    s.cursor.stopped ||
    s.cursor.missing_until !== 0
  )
    return change(s, "This request is no longer open for an answer.");
  if (!d.question.options.includes(c.option))
    return change(s, "Choose an offered option.");
  const id = identity(
    "answer_permission",
    s.session,
    c.epoch,
    c.sequence,
    c.request,
  );
  const payload = decodeAnswerPermission({
    tag: "answer_permission",
    attempt: {
      session: s.session,
      epoch: c.epoch,
      attempt_id: d.question.source.attempt_id,
    },
    answer_id: id,
    request_id: c.request,
    option_id: c.option,
  });
  if (payload instanceof Invalid) return new S.Refusal();
  const decisions = s.decisions.map((x) =>
    x === d
      ? {
          ...x,
          answer_id: id,
          option: c.option,
        }
      : x,
  );
  return change({ ...s, decisions }, "Answer recorded.", [
    effect(payload.tag, id, payload),
  ]);
}
function freeze(s: S.T_State): Result {
  const reason =
    "Restored copy. Check unresolved items with a person before continuing.";
  return change({ ...s, restored: true, reason }, reason);
}
export function command(ctx: Context, s: S.T_State, c: S.T_Command): Result {
  switch (c.tag) {
    case "create":
      return change(s, "Session already exists.");
    case "submit":
      return submit(ctx, s, c.prompt);
    case "start": {
      // The service resolves the provider in its catalog for every new worker.
      // Only a newly admitted start can take over from the previous digest.
      const provider = c.provider;
      if (
        provider.id !== s.provider.id ||
        !provider.enabled ||
        provider.digest.length !== 64
      )
        return change(s, "The session provider is unavailable.");
      const reply = decide(ctx, s, { operation: "start" }, c.admission);
      if (reply instanceof S.Refusal) return reply;
      if (reply.action === undefined) return apply(s, reply);
      if (reply.action !== "start_worker" || s.cursor.phase !== "cold")
        return new S.Refusal("provider", "Cannot replace a running worker.");
      return apply({ ...s, provider }, reply);
    }
    case "resume":
      return c.by === "person"
        ? advance(ctx, s, { operation: "resume" })
        : change(s, "Only a person can resume.");
    case "stop":
      return c.prompt === s.cursor.current
        ? advance(ctx, s, { operation: "stop" })
        : change(s, "That prompt is no longer running.");
    case "approve":
      return answer(s, c);
    case "restart":
      return c.restored
        ? freeze(s)
        : change(s, "Resumed from committed state.");
  }
}

export function worker(ctx: Context, s: S.T_State, w: S.T_Worker): Result {
  const a = w.source;
  if (
    a.session !== s.session ||
    a.epoch !== s.cursor.epoch ||
    a.attempt_id !== s.cursor.attempt_id
  )
    return change(s, reasons.stale);
  const r = decide(ctx, s, {
    operation: w.tag,
    source: a,
    attempt_id: a.attempt_id,
  });
  if (r instanceof S.Refusal) return r;
  if (r.code !== "accepted")
    return r.code === "gap" ? apply(s, r) : change(s, reasons[r.code]);
  if (w.tag === "question") {
    if (w.options.length === 0) return new S.Refusal();
    const prior = s.decisions.some(
      (d) =>
        d.question.source.epoch === a.epoch && d.question.request === w.request,
    );
    if (prior) return change({ ...s, cursor: r.state }, reasons.duplicate);
    return change(
      {
        ...s,
        cursor: r.state,
        decisions: [...s.decisions, { question: w, closed: false }],
      },
      "Approval requested.",
    );
  }
  const p = s.prompts.find((x) => x.attempt_id === a.attempt_id);
  if (p === undefined) return new S.Refusal();
  const ended = w.tag === "finished" || w.tag === "exit";
  const decisions = ended
    ? s.decisions.map((d) =>
        d.question.source.attempt_id === a.attempt_id &&
        !d.closed &&
        d.answer_id === undefined
          ? { ...d, closed: true }
          : d,
      )
    : s.decisions;
  const next = apply(s, r);
  if (next instanceof S.Refusal) return next;
  const prompts =
    w.tag === "finished"
      ? next.state.prompts.map((x) =>
          x.attempt_id === a.attempt_id ? { ...x, reply: w.text } : x,
        )
      : next.state.prompts;
  const base = { ...next.state, decisions, prompts };
  const target = p.submission.notify;
  if (w.tag !== "finished" || target === undefined)
    return change(base, "Worker event recorded.", next.effects);
  const id = identity("notify", s.session, p.submission.id);
  const payload = S.decodeNotifyPayload({
    session: s.session,
    target,
    prompt: p.submission.id,
    text: w.text,
  });
  if (payload instanceof S.Refusal) return payload;
  const notice = {
    id,
    target,
    prompt: p.submission.id,
    text: w.text,
  };
  return change(
    { ...base, notices: [...s.notices, notice] },
    "Completion recorded.",
    [effect("notify", id, payload), ...next.effects],
  );
}

export function settle(
  ctx: Context,
  s: S.T_State,
  id: string,
  outcome: "written" | "not_written" | "unknown" | "timeout",
  proof?: string,
): Result {
  // Native receipts remain authoritative even if this turn fails. The cursor
  // needs outcomes only while a start, prompt or stop can affect scheduling.
  if (
    s.notices.some((n) => n.id === id) ||
    s.decisions.some((d) => d.answer_id === id)
  )
    return change(s, "Consult the native attempt record.");
  if (id !== s.cursor.attempt_id && id !== s.cursor.stop_id)
    return change(s, reasons.stale);
  const operation =
    outcome === "unknown" || proof === "held_as_draft" ? "uncertain" : outcome;
  return advance(ctx, s, { operation, attempt_id: id });
}
