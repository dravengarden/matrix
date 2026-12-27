import { strictJson } from "../../contract/strict-json.ts";
import {
  decodeCoreCall,
  decodeCoreReply,
  Refusal,
  type T_CoreCall,
  type T_CoreReply,
  type T_State,
  type T_Operation,
  type T_Source,
  type T_Admission,
} from "./contract.generated.ts";
import { identity } from "./identity.ts";

export type Core = (call: T_CoreCall) => unknown;
export interface Context {
  readonly core: Core;
  readonly input: string;
}
export interface Step {
  readonly operation: T_Operation;
  readonly attempt_id?: string;
  readonly item?: string;
  readonly source?: T_Source;
}
export function decide(
  ctx: Context,
  s: T_State,
  step: Step,
  admission?: T_Admission,
): T_CoreReply | Refusal {
  const next = identity(step.operation, s.session, ctx.input);
  const call = decodeCoreCall({
    state: s.cursor,
    step: { attempt_id: next, ...step },
    next,
    ...(admission === undefined ? {} : { admission }),
  });
  if (call instanceof Refusal) return call;
  const reply = decodeCoreReply(ctx.core(call));
  if (reply instanceof Refusal || reply.action === undefined) return reply;
  if (
    reply.code !== "accepted" ||
    s.restored ||
    reply.state.missing_until !== 0
  )
    return new Refusal();
  switch (reply.action) {
    case "start_worker":
      return step.operation === "start" &&
        reply.state.attempt_id === next &&
        reply.state.phase === "starting"
        ? reply
        : new Refusal();
    case "stop":
      return step.operation === "stop" && reply.state.stop_id === next
        ? reply
        : new Refusal();
    case "write_prompt":
      return reply.state.phase === "writing" &&
        !reply.state.stopped &&
        reply.state.attempt_id === next &&
        reply.state.current !== undefined &&
        s.prompts.some(
          (p) =>
            p.submission.id === reply.state.current &&
            p.location === "waiting" &&
            p.attempt_id === undefined,
        )
        ? reply
        : new Refusal();
  }
}

function callable(
  value: unknown,
): value is (...args: readonly number[]) => unknown {
  return typeof value === "function";
}

// Provisional JSON ABI. A module instance belongs to one actor input only.
export function wasm(module: WebAssembly.Module): Core {
  const {
    memory,
    alloc,
    decide: run,
    result_len: length,
  } = new WebAssembly.Instance(module).exports;
  return (call) => {
    if (
      !(memory instanceof WebAssembly.Memory) ||
      !callable(alloc) ||
      !callable(run) ||
      !callable(length)
    )
      return new Refusal();
    const bytes = new TextEncoder().encode(JSON.stringify(call));
    const ptr = alloc(bytes.length);
    if (typeof ptr !== "number" || !Number.isSafeInteger(ptr) || ptr < 0)
      return new Refusal();
    new Uint8Array(memory.buffer, ptr, bytes.length).set(bytes);
    const address = run(ptr, bytes.length);
    const size = length();
    if (
      typeof address !== "number" ||
      typeof size !== "number" ||
      !Number.isSafeInteger(address) ||
      !Number.isSafeInteger(size) ||
      address < 0 ||
      size < 1 ||
      size > 131072
    )
      return new Refusal();
    return strictJson(
      new TextDecoder("utf-8", { fatal: true }).decode(
        new Uint8Array(memory.buffer, address, size),
      ),
      131072,
      12,
    );
  };
}
