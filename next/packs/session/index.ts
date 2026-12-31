import * as A from "../../contract/contract.generated.ts";
import { strictJson } from "../../contract/strict-json.ts";
import * as S from "./contract.generated.ts";
import { wasm, type Context, type Core } from "./core.ts";
import { create, command, worker, settle, type Result } from "./session.ts";

// A rejected turn must not look like a committed proposal. The host keeps the
// input alongside this bounded diagnostic. Never echo prompt text into it.
function read(data: string): unknown {
  return strictJson(data, 1048576, 24);
}
function badCommand(error: S.Refusal, fallback: string): S.Refusal {
  if (error.field === "first.text" || error.field === "prompt.text")
    return new S.Refusal(
      error.field,
      "Prompt text must be at most 8192 characters.",
    );
  return new S.Refusal("input.payload", fallback);
}

function rejected(state: string, reason: string): A.T_Proposal | A.Refusal {
  return A.decodeProposal({
    answer: { tag: "not_accepted", reason },
    state,
    log: [reason],
    messages: [],
    timers: [],
    effects: [],
  });
}
function reduce(ctx: Context, state: string, input: A.T_Input): Result {
  if (state === "") {
    if (input.tag !== "message")
      return new S.Refusal("input.tag", "Create the session first.");
    const c = S.decodeCommand(read(input.payload));
    if (c instanceof S.Refusal)
      return badCommand(c, "Expected a valid creation request.");
    if (c.tag !== "create")
      return new S.Refusal(
        "input.payload",
        "Expected a valid creation request.",
      );
    if (!c.provider.enabled || c.provider.digest.length !== 64)
      return new S.Refusal(
        "provider",
        "An enabled provider with a pinned digest is required.",
      );
    if (c.first?.text.trim() === "")
      return new S.Refusal("first.text", "A prompt needs text.");
    return create(ctx, c);
  }
  const s = S.decodeState(read(state));
  if (s instanceof S.Refusal)
    return new S.Refusal(
      "state",
      "Session state is unreadable. Keep the prior record.",
    );
  if (s.restored)
    return { declined: true, state: s, reason: s.reason, effects: [] };
  switch (input.tag) {
    case "message": {
      const c = S.decodeCommand(read(input.payload));
      return c instanceof S.Refusal
        ? badCommand(c, "Unsupported or malformed session command.")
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
    if (a instanceof A.Refusal) return new A.Refusal(a.field, a.rule);
    const result = reduce({ core, input: a.input_id }, a.state, a.input);
    if (
      result instanceof S.Refusal &&
      a.input.tag === "message" &&
      (result.field === "provider" ||
        result.field === "first.text" ||
        result.field === "prompt.text")
    )
      return rejected(a.state, result.rule);
    if (result instanceof S.Refusal)
      return new A.Refusal(
        result.field === "" ? "turn" : result.field,
        result.rule,
      );
    const state = JSON.stringify(result.state);
    // Keep headroom for Stop and terminal events even with a full queue.
    const message = a.input.tag === "message";
    if (message && result.declined === true)
      return rejected(a.state, result.reason);
    if (!A.isState(state))
      return new A.Refusal("state", "Session storage limit reached.");
    const timers = result.effects.map((e) => ({
      due_ms: a.now_ms + 30000,
      timer: { tag: "timer", timer_id: e.effect_id, payload: e.kind },
    }));
    const proposal = A.decodeProposal({
      state,
      ...(message ? { answer: { tag: "accepted" } } : {}),
      log: [result.reason],
      messages: [],
      timers,
      effects: result.effects,
    });
    return proposal instanceof A.Refusal
      ? new A.Refusal(proposal.field, proposal.rule)
      : proposal;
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

export { view } from "./view.ts";
