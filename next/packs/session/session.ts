import {
  decodeAnswerIntent,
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
function decline(state: S.T_State, reason: string): Change {
  return { state, reason, effects: [], declined: true };
}
export interface Change {
  readonly declined?: true;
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
function apply(s: S.T_State, r: S.T_CoreReply, turnOnly = false): Result {
  // Keep the target and stop attempt. Only its matching Finished can
  // advance the queue. Never lift an earlier Stop or a separate pause.
  const cancel = r.action === "stop" && turnOnly && !s.cursor.stopped;
  const c = cancel ? { ...r.state, stopped: false } : r.state;
  const base = { ...s, cursor: c, reason: reasons[r.code] };
  if (r.action === "stop") base.paused_by_stop = true;
  if (!c.stopped || c.phase === "cold") delete base.paused_by_stop;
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
      const prompt = s.prompts.find((p) => p.id === c.current);
      const payload = S.decodeWritePayload({
        ...attempt,
        prompt: { prompt: prompt?.id, text_id: prompt?.id },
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
        : change({ ...base, reason: cancel ? "Stopping the current turn." : reasons.stopped }, "Stop requested.", [
            effect("stop", payload.attempt_id, payload),
          ]);
    }
  }
}
function advance(
  ctx: Context,
  s: S.T_State,
  step: Step & { readonly turnOnly?: boolean },
  admission?: S.T_Admission,
): Result {
  const { turnOnly, ...operation } = step;
  const r = decide(ctx, s, operation, admission);
  if (r instanceof S.Refusal) return r;
  if (
    (step.operation === "resume" || step.operation === "stop") &&
    r.code !== "accepted"
  )
    return decline(s, reasons[r.code]);
  if (
    step.operation === "not_written" &&
    r.code === "accepted" &&
    s.cursor.current !== undefined &&
    r.state.current !== s.cursor.current
  )
    return apply(
      { ...s, prompts: s.prompts.filter((p) => p.id !== s.cursor.current) },
      r,
    );
  if (r.code === "stale" || r.code === "duplicate")
    return change(s, reasons[r.code]);
  return apply(s, r, turnOnly);
}
function submit(
  ctx: Context,
  s: S.T_State,
  prompt: S.T_Submission,
  front = false,
): Result {
  if (s.prompts.some((p) => p.id === prompt.id))
    return decline(s, "Prompt ID already used.");
  if (prompt.text.trim() === "") return decline(s, "A prompt needs text.");
  if (s.prompts.length >= 128) return decline(s, reasons.limit);
  const next = S.decodeState({
    ...s,
    prompts: [
      ...s.prompts,
      {
        id: prompt.id,
        ...(prompt.notify === undefined ? {} : { notify: prompt.notify }),
      },
    ],
  });
  if (next instanceof S.Refusal) return next;
  const r = decide(ctx, next, { operation: "submit", item: prompt.id });
  if (r instanceof S.Refusal) return r;
  if (r.code !== "accepted") return decline(s, reasons[r.code]);
  const { queue } = r.state;
  const accepted = apply(
    next,
    front && queue.includes(prompt.id)
      ? {
          ...r,
          state: {
            ...r.state,
            queue: [prompt.id, ...queue.filter((id) => id !== prompt.id)],
          },
        }
      : r,
  );
  // Control and terminal events must still fit at the intake boundary.
  if (
    !(accepted instanceof S.Refusal) &&
    Array.from(JSON.stringify(accepted.state)).length > 98000
  )
    return decline(s, reasons.limit);
  return accepted;
}
export function create(ctx: Context, c: S.T_Create): Result {
  const initial = S.decodeState({
    session: c.session,
    provider: c.provider,
    prompts: [],
    decisions: [],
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
  if (c.by !== "person") return decline(s, "Only a person can answer.");
  if (
    d === undefined ||
    d.answer_id !== undefined ||
    d.question.source.attempt_id !== s.cursor.attempt_id ||
    s.cursor.epoch !== c.epoch ||
    s.cursor.phase !== "running" ||
    s.cursor.stopped ||
    s.cursor.missing_until !== 0
  )
    return decline(s, "This request is no longer open for an answer.");
  if (!d.question.options.includes(c.option))
    return decline(s, "Choose an offered option.");
  const id = identity(
    "answer_permission",
    s.session,
    c.epoch,
    c.sequence,
    c.request,
    ...(d.retry_after === undefined ? [] : [d.retry_after]),
  );
  const payload = decodeAnswerIntent({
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
function startWorker(ctx: Context, s: S.T_State, c: S.T_RestartGate): Result {
  // The service resolves the provider in its catalog for every new worker.
  // Only a newly admitted start can take over from the previous digest.
  const provider = c.provider;
  if (
    provider.id !== s.provider.id ||
    !provider.enabled ||
    provider.digest.length !== 64
  )
    return decline(s, "The session provider is unavailable.");
  const reply = decide(ctx, s, { operation: "start" }, c.admission);
  if (reply instanceof S.Refusal) return reply;
  if (reply.action === undefined) return decline(s, reasons[reply.code]);
  if (reply.action !== "start_worker" || s.cursor.phase !== "cold")
    return new S.Refusal("provider", "Cannot replace a running worker.");
  return apply({ ...s, provider }, reply);
}

// Resume only inside this proposal. A denied start keeps the original hold.
function afterIdle(ctx: Context, s: S.T_State, c: S.T_Submit): Result {
  const queued = submit(ctx, s, c.prompt, c.front);
  if (
    queued instanceof S.Refusal ||
    queued.declined === true ||
    s.normal_idle !== true
  )
    return queued;
  const held = { ...queued.state, normal_idle: false };
  const gate = c.start;
  if (
    gate === undefined ||
    gate.provider.idle_restart !== true ||
    s.provider.idle_restart !== true
  )
    return change({ ...held, reason: reasons.stopped }, reasons.stopped);
  const resumed = advance(ctx, held, { operation: "resume" });
  if (resumed instanceof S.Refusal) return resumed;
  if (resumed.effects.length !== 0 || resumed.declined === true)
    return new S.Refusal();
  const started = startWorker(ctx, resumed.state, gate);
  if (started instanceof S.Refusal) return started;
  return started.declined === true
    ? change({ ...held, reason: started.reason }, started.reason)
    : started;
}
function afterStop(ctx: Context, s: S.T_State, c: S.T_Submit): Result {
  const choice = c.after_stop;
  const { queue, stopped, phase, stop_id, missing_until } = s.cursor;
  if (
    s.paused_by_stop !== true ||
    !stopped ||
    s.restored ||
    c.prompt.by !== "person" ||
    (phase !== "ready" && phase !== "running")
  ) {
    return choice === undefined
      ? afterIdle(ctx, s, c)
      : decline(s, "This queue is no longer waiting for a decision.");
  }
  if (stop_id !== undefined || missing_until !== 0)
    return decline(s, "Wait for the previous turn to stop.");
  if (queue.length !== 0 && choice === undefined)
    return decline(
      s,
      "Choose whether to send or drop the older queued prompts.",
    );
  if (
    choice !== undefined &&
    (queue.length === 0 || !same(choice.prompts, queue))
  )
    return decline(s, "The queue changed. Review it again.");
  // Submit while still stopped. If either decision fails, publish neither.
  const base =
    choice?.action === "drop"
      ? {
          ...s,
          prompts: s.prompts.filter((p) => !queue.includes(p.id)),
          cursor: { ...s.cursor, queue: [] },
        }
      : s;
  const queued = submit(ctx, base, c.prompt, c.front);
  if (queued instanceof S.Refusal) return queued;
  if (queued.declined === true) return decline(s, queued.reason);
  const resumed = advance(
    ctx,
    { ...queued.state, paused_by_stop: false },
    { operation: "resume" },
  );
  if (resumed instanceof S.Refusal) return resumed;
  return resumed.declined === true ? decline(s, resumed.reason) : resumed;
}

const same = (a: readonly string[], b: readonly string[]) =>
  a.length === b.length && a.every((id, i) => b[i] === id);

// A person takes one prompt out of its turn. A running turn is never cut:
// the prompt then goes first behind it.
function sendNow(ctx: Context, s: S.T_State, c: S.T_SendNow): Result {
  if (c.by !== "person") return decline(s, "Only a person can edit the queue.");
  const { queue, phase, stop_id, stopped, missing_until } = s.cursor;
  if (!queue.includes(c.prompt)) return decline(s, "Prompt is no longer queued.");
  if (phase === "uncertain") return decline(s, reasons.uncertain);
  if (missing_until !== 0) return decline(s, reasons.gap);
  if (stop_id !== undefined || (stopped && phase !== "ready" && phase !== "cold"))
    return decline(s, "Wait for the previous turn to stop.");
  const first = {
    ...s,
    cursor: { ...s.cursor, queue: [c.prompt, ...queue.filter((id) => id !== c.prompt)] },
  };
  // The service follows a cold session with Resume and Start in one decision.
  return phase === "ready"
    ? advance(ctx, { ...first, normal_idle: false, paused_by_stop: false }, { operation: "resume" })
    : change(first, "Prompt goes first.");
}

export function command(ctx: Context, s: S.T_State, c: S.T_Command): Result {
  switch (c.tag) {
    case "create":
      return decline(s, "Session already exists.");
    case "submit": {
      if (c.defer === undefined) return afterStop(ctx, s, c);
      if (c.defer !== s.cursor.epoch || c.after_stop !== undefined ||
          (s.cursor.phase !== "ready" && s.cursor.phase !== "cold"))
        return decline(s, "Worker changed during hibernation.");
      // Queue through the usual core limits without dispatching to a worker
      // whose final state is unknown. Preserve the person's Stop decision.
      const queued = submit(ctx, { ...s, cursor: { ...s.cursor, stopped: true } }, c.prompt, c.front);
      if (queued instanceof S.Refusal || queued.declined === true) return queued;
      return change({ ...queued.state, cursor: { ...queued.state.cursor, stopped: s.cursor.stopped } },
        "Waiting for worker hibernation evidence.");
    }
    case "idle_wake": {
      if (s.cursor.epoch !== c.epoch || s.cursor.queue[0] !== c.head ||
          s.paused_by_stop === true || s.restored || s.cursor.missing_until !== 0)
        return decline(s, "Queue changed during hibernation.");
      if (c.start === undefined)
        return s.cursor.phase === "ready" && !s.cursor.stopped
          ? advance(ctx, s, { operation: "resume" })
          : decline(s, "Worker is unavailable.");
      if (s.normal_idle !== true || s.provider.idle_restart !== true ||
          c.start.provider.idle_restart !== true || s.cursor.phase !== "cold")
        return decline(s, "Automatic restart unavailable.");
      const resumed = advance(ctx, { ...s, normal_idle: false }, { operation: "resume" });
      if (resumed instanceof S.Refusal || resumed.declined === true) return resumed;
      return startWorker(ctx, resumed.state, c.start);
    }
    case "start":
      return startWorker(ctx, s, c);
    case "resume":
      return c.by === "person"
        ? advance(
            ctx,
            { ...s, normal_idle: false, paused_by_stop: false },
            { operation: "resume" },
          )
        : decline(s, "Only a person can resume.");
    case "withdraw":
    case "replace":
    case "reorder": {
      if (c.by !== "person") return decline(s, "Only a person can edit the queue.");
      const queue = s.cursor.queue;
      if (c.tag === "reorder") {
        if (
          !same(c.expected, queue) ||
          c.prompts.length !== queue.length ||
          new Set(c.prompts).size !== queue.length ||
          c.prompts.some((id) => !queue.includes(id))
        ) return decline(s, "Review the current queue order.");
        return change({ ...s, cursor: { ...s.cursor, queue: c.prompts } }, "Queue reordered.");
      }
      if (!queue.includes(c.prompt)) return decline(s, "Prompt is no longer queued.");
      if (c.tag === "replace") {
        // The native receipt owns the edited text under the same prompt ID.
        return c.text.trim() !== ""
          ? change(s, "Prompt replaced.")
          : decline(s, "Empty prompt.");
      }
      return change({
        ...s,
        prompts: s.prompts.filter((p) => p.id !== c.prompt),
        cursor: { ...s.cursor, queue: queue.filter((id) => id !== c.prompt) },
      }, "Prompt withdrawn.");
    }
    case "send_now":
      return sendNow(ctx, s, c);
    case "clear":
      if (c.by !== "person") return decline(s, "Only a person can edit the queue.");
      if (c.expected.length === 0 || !same(c.expected, s.cursor.queue))
        return decline(s, "The queue changed. Review it again.");
      return change({
        ...s,
        prompts: s.prompts.filter((p) => !c.expected.includes(p.id)),
        cursor: { ...s.cursor, queue: [] },
      }, "Queue cleared.");
    case "stop":
      return c.prompt === s.cursor.current
        ? advance(ctx, s, { operation: "stop", turnOnly: c.turn_only === true })
        : decline(s, "That prompt is no longer running.");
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
    (w.tag !== "exit" &&
      (a.attempt_id === undefined || a.attempt_id !== s.cursor.attempt_id))
  )
    return change(s, reasons.stale);
  const r = decide(ctx, s, {
    operation: w.tag,
    source: a,
    ...(a.attempt_id === undefined ? {} : { attempt_id: a.attempt_id }),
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
        decisions: [...s.decisions, { question: w }],
      },
      "Approval requested.",
    );
  }
  if (w.tag === "echo") return apply(s, r);
  const p = s.prompts.find((x) => x.id === s.cursor.current);
  if (
    w.tag === "finished" &&
    (p === undefined || (w.reply !== undefined && w.reply.prompt !== p.id))
  )
    return new S.Refusal("reply", "Reply does not match the running prompt.");
  const normal_idle =
    w.tag === "exit" &&
    w.normal_idle === true &&
    s.cursor.phase === "ready" &&
    !s.cursor.stopped &&
    s.cursor.missing_until === 0 &&
    s.cursor.current === undefined;
  const next = apply(
    {
      ...s,
      normal_idle,
      decisions: [],
      prompts: s.prompts.filter((x) => x !== p),
    },
    r,
  );
  if (
    next instanceof S.Refusal ||
    w.tag !== "finished" ||
    p?.notify === undefined
  )
    return next;
  const id = identity("notify", s.session, p.id);
  const payload = S.decodeNotifyPayload({
    session: s.session,
    target: p.notify,
    prompt: p.id,
    ...(w.reply === undefined ? {} : { reply: w.reply }),
  });
  if (payload instanceof S.Refusal) return payload;
  return change(next.state, "Completion recorded.", [
    effect("notify", id, payload),
    ...next.effects,
  ]);
}

export function settle(
  ctx: Context,
  s: S.T_State,
  id: string,
  outcome: "written" | "not_written" | "unknown" | "timeout",
  proof?: string,
): Result {
  const answer = s.decisions.find((d) => d.answer_id === id);
  if (answer !== undefined) {
    if (outcome === "written")
      return change(
        { ...s, decisions: s.decisions.filter((d) => d !== answer) },
        "Question closed.",
      );
    if (
      outcome !== "not_written" ||
      proof === undefined ||
      proof === "held_as_draft" ||
      answer.question.source.attempt_id !== s.cursor.attempt_id
    )
      return change(s, "Consult the native attempt record.");
    const decisions = s.decisions.map((d) =>
      d === answer ? { question: d.question, retry_after: id } : d,
    );
    return change(
      { ...s, decisions },
      "Answer was not written. Choose an option again.",
    );
  }
  if (id !== s.cursor.attempt_id && id !== s.cursor.stop_id)
    return change(s, reasons.stale);
  // A native retirement won the claim before any write. Release just that
  // notice or ended call, preserving Stop and allowing queued work to run.
  const released = proof === "call-taken-back" ||
    (proof === "notice-deferred" && s.cursor.current?.startsWith("notice:") === true);
  if (
    outcome === "not_written" && released && id === s.cursor.attempt_id &&
    s.cursor.missing_until === 0 && !s.cursor.stopped &&
    s.cursor.stop_id === undefined && s.paused_by_stop !== true
  ) {
    const closed = advance(ctx, s, { operation: "not_written", attempt_id: id });
    if (closed instanceof S.Refusal || closed.state.cursor.current !== undefined) return closed;
    return advance(ctx, closed.state, { operation: "resume" });
  }
  const operation =
    outcome === "unknown" || proof === "held_as_draft" ? "uncertain" : outcome;
  return advance(ctx, s, { operation, attempt_id: id });
}
