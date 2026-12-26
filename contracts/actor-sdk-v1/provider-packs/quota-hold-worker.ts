import { transition, validateIdentifier, validateNonnegativeInteger } from "../transition.ts";
import type { HostRequest, ActorSnapshot, TransitionEnvelope } from "../types.ts";
import {
  initialQuotaState,
  onPostExpiryDispatchResult,
  type QuotaHoldState,
  recordAccountWideLimit,
  recordGroupRateLimit,
} from "./quota-hold.ts";

type Settlement = {
  readonly group: string | null;
  readonly exhausted: boolean;
  readonly resetAtMs: number | null;
};

/** The holds, and the Controller's control revision they account for. */
export type QuotaActorState = QuotaHoldState & { readonly revision: number };

type QuotaChange =
  | {
      readonly type: "refuse";
      readonly group: string | null;
      readonly nowMs: number;
      readonly resetAtMs: number | null;
    }
  | { readonly type: "settle"; readonly nowMs: number; readonly settlements: readonly Settlement[] }
  | { readonly type: "clear" };

export type QuotaInput =
  | { readonly type: "restore"; readonly state: QuotaActorState }
  | (QuotaChange & { readonly revision: number });

function next(state: QuotaHoldState, input: QuotaChange): QuotaHoldState | Error {
  switch (input.type) {
    case "refuse":
      return input.group === null
        ? recordAccountWideLimit(state, input.nowMs, input.resetAtMs)
        : recordGroupRateLimit(state, input.group, input.nowMs, input.resetAtMs);
    case "settle":
      return input.settlements.reduce(
        (held, { group, exhausted, resetAtMs }) =>
          onPostExpiryDispatchResult(held, group, input.nowMs, exhausted, resetAtMs),
        state,
      );
    case "clear":
      return initialQuotaState(state.accountId);
    default:
      return new Error("Unknown quota input");
  }
}

/** Repeat one Controller change. The Controller dispatches, so no wake or effect is proposed. */
export function proposeQuotaChange(
  { actorId, version, state }: ActorSnapshot<QuotaActorState | null>,
  opId: string,
  input: QuotaInput,
): TransitionEnvelope<QuotaActorState> {
  let held: QuotaActorState;
  if (input.type === "restore") {
    validateIdentifier("accountId", input.state.accountId);
    held = input.state;
  } else {
    if (state === null) throw new Error("Quota actor has no account yet");
    validateNonnegativeInteger("revision", input.revision);
    const decision = next(state, input);
    if (decision instanceof Error) throw decision;
    held = { ...decision, revision: input.revision };
  }
  return transition<QuotaActorState>(actorId, version, opId)
    .setState(held)
    .appendLog({ event: input.type, accountId: held.accountId })
    .build();
}

type TransitionRequest = {
  readonly snapshot: ActorSnapshot<QuotaActorState | null>;
  readonly op_id: string;
  readonly input: QuotaInput;
};

export default {
  async fetch(request: HostRequest<TransitionRequest>): Promise<Response> {
    const { pathname } = new URL(request.url);
    if (pathname === "/healthz") return new Response("ok");
    if (request.method !== "POST" || pathname !== "/transition")
      return new Response(null, { status: 400 });
    try {
      const { snapshot, op_id, input } = await request.json();
      return new Response(JSON.stringify(proposeQuotaChange(snapshot, op_id, input)));
    } catch {
      return new Response(null, { status: 422 });
    }
  },
};
