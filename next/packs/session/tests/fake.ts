// Small recording double for the generated port. No text or provider rules.
import type { T_CoreCall, T_Cursor } from "../contract.generated.ts";

function dispatch(
  s: Omit<T_Cursor, "missing_until"> & { readonly missing_until: number },
  next: string,
): unknown {
  const [current, ...queue] = s.queue;
  if (
    s.phase !== "ready" ||
    s.stopped ||
    s.missing_until !== 0 ||
    current === undefined
  )
    return { state: s, code: "accepted" };
  return {
    state: { ...s, queue, current, phase: "writing", attempt_id: next },
    code: "accepted",
    action: "write_prompt",
  };
}

export function fake({
  state: s,
  step: t,
  next,
  admission: g,
}: T_CoreCall): unknown {
  const { attempt_id, current, stop_id, ...idle } = s;
  const no = (code: string) => ({ state: s, code });
  const yes = (state: unknown, action?: string) => ({
    state,
    code: "accepted",
    ...(action === undefined ? {} : { action }),
  });
  switch (t.operation) {
    case "submit":
      if (t.item === undefined || s.queue.length >= 128) return no("limit");
      return dispatch({ ...s, queue: [...s.queue, t.item] }, next);
    case "start":
      if (s.phase !== "cold") return no("busy");
      if (s.stopped) return no("stopped");
      if (g === undefined || g.held) return no("held");
      if (!g.spaced) return no("spacing");
      if (g.brake) return no("brake");
      if (s.epoch === Number.MAX_SAFE_INTEGER) return no("limit");
      return yes(
        {
          ...s,
          phase: "starting",
          epoch: s.epoch + 1,
          starts: Math.min(s.starts + 1, Number.MAX_SAFE_INTEGER),
          attempt_id: next,
        },
        "start_worker",
      );
    case "resume":
      if (stop_id !== undefined) return no("busy");
      return dispatch({ ...s, stopped: false }, next);
    case "stop":
      if (stop_id !== undefined && s.phase !== "running") return no("duplicate");
      if (current === undefined || s.missing_until !== 0)
        return yes({ ...s, stopped: true });
      return yes({ ...s, stopped: true, stop_id: next }, "stop");
    case "restart":
      return no("accepted");
    case "timeout":
    case "uncertain":
    case "written":
    case "not_written":
      if (t.attempt_id === stop_id) {
        if (t.operation === "uncertain" || t.operation === "timeout")
          return yes(s);
        const { stop_id: settled, ...remaining } = s;
        return settled === undefined ? no("stale") : yes(remaining);
      }
      if (t.attempt_id !== attempt_id || s.phase === "running")
        return no("stale");
      if (s.missing_until !== 0) return no("gap");
      if (t.operation === "timeout" || t.operation === "uncertain")
        return yes({ ...s, phase: "uncertain" });
      if (t.operation === "not_written")
        return yes({
          ...idle,
          phase: current === undefined ? "cold" : "ready",
          stopped: current !== undefined || s.stopped,
        });
      if (current === undefined)
        return dispatch({ ...idle, phase: "ready" }, next);
      return yes({ ...s, phase: "running" });
    case "echo":
    case "finished":
    case "question":
    case "exit": {
      const a = t.source;
      if (
        a === undefined ||
        s.phase === "cold" ||
        a.epoch !== s.epoch ||
        (t.operation !== "exit" &&
          (current === undefined ||
            a.attempt_id !== attempt_id ||
            a.attempt_id !== t.attempt_id))
      )
        return no("stale");
      if (a.sequence <= s.through) return no("duplicate");
      if (a.sequence !== s.through + 1)
        return {
          state: { ...s, missing_until: Math.max(a.sequence, s.missing_until) },
          code: "gap",
        };
      if (
        a.sequence < s.missing_until &&
        (t.operation === "exit" || t.operation === "finished")
      )
        return no("gap");
      const seq = {
        through: a.sequence,
        missing_until: a.sequence >= s.missing_until ? 0 : s.missing_until,
      };
      if (t.operation === "exit")
        return yes({ ...idle, ...seq, phase: "cold", stopped: true });
      if (t.operation === "finished")
        return dispatch({ ...idle, ...seq, phase: "ready" }, next);
      return yes({ ...s, ...seq, phase: "running" });
    }
  }
}
