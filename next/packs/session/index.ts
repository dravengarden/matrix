import * as A from "../../contract/contract.generated.ts";
import { strictJson } from "../../contract/strict-json.ts";
import * as S from "./contract.generated.ts";
import { wasm, type Context, type Core } from "./core.ts";
import { create, command, worker, settle, type Result } from "./session.ts";

// A rejected turn must not look like a committed proposal. The host keeps the
// input alongside this bounded diagnostic. Never echo prompt text into it.
class Rejected {
  readonly field: string;
  readonly rule: string;
  constructor(field: string, rule: string) {
    this.field = field;
    this.rule = rule;
  }
  refusal(): A.Refusal {
    return Object.assign(new A.Refusal(), {
      field: this.field,
      rule: this.rule,
    });
  }
}
function read(data: string): unknown {
  return strictJson(data, 1048576, 24);
}
function reduce(
  ctx: Context,
  state: string,
  input: A.T_Input,
): Result | Rejected {
  if (state === "") {
    if (input.tag !== "message")
      return new Rejected("input.tag", "Create the session first.");
    const c = S.decodeCommand(read(input.payload));
    if (c instanceof S.Refusal || c.tag !== "create")
      return new Rejected(
        "input.payload",
        "Expected a valid creation request.",
      );
    if (!c.provider.enabled || c.provider.digest.length !== 64)
      return new Rejected(
        "provider",
        "An enabled provider with a pinned digest is required.",
      );
    if (c.first?.text.trim() === "")
      return new Rejected("first.text", "A prompt needs text.");
    return create(ctx, c);
  }
  const s = S.decodeState(read(state));
  if (s instanceof S.Refusal)
    return new Rejected(
      "state",
      "Session state is unreadable. Keep the prior record.",
    );
  if (s.restored) return { state: s, reason: s.reason, effects: [] };
  switch (input.tag) {
    case "message": {
      const c = S.decodeCommand(read(input.payload));
      return c instanceof S.Refusal
        ? new Rejected(
            "input.payload",
            "Unsupported or malformed session command.",
          )
        : command(ctx, s, c);
    }
    case "worker_event": {
      const w = S.decodeWorker(read(input.payload));
      return w instanceof S.Refusal ? w : worker(ctx, s, w);
    }
    case "effect_result":
      return settle(
        ctx,
        s,
        input.attempt_id,
        input.outcome.tag,
        input.outcome.tag === "not_written" ? input.outcome.proof : undefined,
      );
    case "timer":
      return settle(ctx, s, input.timer_id, "timeout");
  }
}

export function propose(raw: unknown, core: Core): A.T_Proposal | A.Refusal {
  try {
    const a = A.decodeActorInput(raw);
    if (a instanceof A.Refusal) return a;
    const result = reduce({ core, input: a.input_id }, a.state, a.input);
    if (result instanceof Rejected) return result.refusal();
    if (result instanceof S.Refusal)
      return new Rejected(
        "turn",
        "Invalid event, core reply or session limit.",
      ).refusal();
    const state = JSON.stringify(result.state);
    if (new TextEncoder().encode(state).length > 1048576)
      return new Rejected("state", "Session storage limit reached.").refusal();
    const timers = result.effects.map((e) => ({
      due_ms: a.now_ms + 30000,
      timer: { tag: "timer", timer_id: e.effect_id, payload: e.kind },
    }));
    return A.decodeProposal({
      state,
      log: [result.reason],
      messages: [],
      timers,
      effects: result.effects,
    });
  } catch {
    return new A.Refusal();
  }
}

export function turn(
  input: A.T_ActorInput,
  modules: ReadonlyMap<string, WebAssembly.Module>,
): A.T_Proposal | A.Refusal {
  try {
    for (const [digest, module] of modules) {
      if (modules.size === 1 && /^[0-9a-f]{64}$/u.test(digest))
        return propose(input, wasm(module));
    }
  } catch {
    return new A.Refusal();
  }
  return new A.Refusal();
}

interface View {
  readonly state: S.T_State;
  readonly waitingForPerson: readonly S.T_Decision[];
  readonly unconfirmed: readonly S.T_Notice[];
  readonly originalSession: string | undefined;
}
export function view(data: string): View | S.Refusal {
  try {
    const state = S.decodeState(read(data));
    if (state instanceof S.Refusal) return state;
    return {
      state,
      waitingForPerson: state.decisions.filter(
        (d) => d.progress === "pending" && d.answer_id === undefined,
      ),
      unconfirmed: state.notices.filter(
        (n) => n.progress === "pending" || n.progress === "uncertain",
      ),
      originalSession:
        state.prompts.some((p) => p.check_original === true) ||
        state.decisions.some((d) => d.progress === "uncertain") ||
        state.cursor.phase === "uncertain" ||
        state.restored
          ? "/sessions/" + encodeURIComponent(state.session)
          : undefined,
    };
  } catch {
    return new S.Refusal();
  }
}
