import { ActorTestHarness } from "../../contracts/actor-sdk-v1/harness.ts";
import { canonicalJson } from "../../contracts/actor-sdk-v1/transition.ts";
import type { TransitionEnvelope, WakeTimer } from "../../contracts/actor-sdk-v1/types.ts";
import { strictJson } from "../../contracts/strict-json.ts";
import { check, record, type Candidate } from "./build.ts";
import type { Fits } from "./preflight.ts";

// A read-only Pack may return state and events. The SDK harness below also
// supports exercising queues and effects directly in actor unit tests.
function readOnlyProposal(raw: unknown): raw is TransitionEnvelope<unknown> {
  if (
    !record(raw) ||
    typeof raw["actorId"] !== "string" ||
    typeof raw["opId"] !== "string" ||
    !Number.isSafeInteger(raw["expectedVersion"]) ||
    !Array.isArray(raw["events"])
  )
    return false;
  const empty = ["objects", "messages", "wakes", "effects", "resources", "reservations"];
  const keys = [...empty, "actorId", "opId", "expectedVersion", "events", "state"];
  return (
    Object.keys(raw).every((key) => keys.includes(key)) &&
    empty.every((key) => Array.isArray(raw[key]) && raw[key].length === 0)
  );
}

export class FakeHost extends ActorTestHarness<unknown> {
  private clock = 0;

  constructor(actorId: string, initialState: unknown) {
    super({ actorId, initialState, dailyCapMinor: 0 });
  }

  override advanceClockAndFireWakes(nowMs: number): readonly WakeTimer[] {
    const due = super.advanceClockAndFireWakes(nowMs);
    this.clock = nowMs;
    return due;
  }

  request(opId: string, input: Readonly<Record<string, unknown>>): Request {
    return new Request("https://pack.invalid/transition", {
      method: "POST",
      body: JSON.stringify({
        snapshot: this.snapshot,
        op_id: opId,
        input: { ...input, nowMs: this.clock },
      }),
    });
  }
}

export type Dispatch = (request: Request) => Promise<Response>;

export async function loadWorker(source: string): Promise<Dispatch> {
  // Run the actual bundle in Bun. Only use trusted checkout code, as with bun test.
  const module: unknown = await import(
    "data:text/javascript;base64," + Buffer.from(source).toString("base64")
  );
  check(record(module) && record(module["default"]), "missing worker");
  const worker = module["default"];
  const handle = worker["fetch"];
  check(typeof handle === "function", "missing fetch");
  return async (request) => {
    const reply: unknown = await handle.call(worker, request);
    check(reply instanceof Response, "worker returned no response");
    return reply;
  };
}

export async function health(dispatch: Dispatch): Promise<void> {
  const response = await dispatch(new Request("https://pack.invalid/healthz"));
  check(response.status === 200 && (await response.text()) === "ok", "health check failed");
}

export async function replay(
  candidate: Pick<Candidate, "prefix">,
  samples: unknown,
  fits: Fits,
  dispatch: Dispatch,
): Promise<number> {
  await health(dispatch);
  check(
    record(samples) &&
      typeof samples["actorId"] === "string" &&
      samples["actorId"].startsWith(candidate.prefix) &&
      Array.isArray(samples["turns"]),
    "invalid replay",
  );
  const initial = samples["initialState"];
  check(initial === null || fits("state", initial), "invalid initial state");
  const host = new FakeHost(samples["actorId"], initial);
  let accepted = 0;
  let refused = 0;
  for (const [index, turn] of samples["turns"].entries()) {
    check(
      record(turn) &&
        typeof turn["opId"] === "string" &&
        typeof turn["nowMs"] === "number" &&
        record(turn["input"]) &&
        !Object.hasOwn(turn["input"], "nowMs"),
      "invalid turn " + index,
    );
    const op = turn["opId"];
    host.advanceClockAndFireWakes(turn["nowMs"]);
    const request = host.request(op, turn["input"]);
    const valid = fits("command", { ...turn["input"], nowMs: turn["nowMs"] });
    const response = await dispatch(request);
    if (turn["expect"] === "refuse") {
      check(response.status === 422, "expected refusal at turn " + index);
      if (!valid) refused++;
      continue;
    }
    check(valid && response.status === 200, "expected success at turn " + index);
    const proposal = strictJson(await response.text(), 1024 * 1024, 32);
    check(
      readOnlyProposal(proposal) &&
        proposal.opId === op &&
        proposal.expectedVersion === host.snapshot.version &&
        proposal.actorId === samples["actorId"],
      "wrong envelope at turn " + index,
    );
    check(
      proposal.state === undefined || fits("state", proposal.state),
      "bad state at turn " + index,
    );
    check(
      canonicalJson(turn["expect"]) ===
        canonicalJson({
          state: proposal.state === undefined ? host.snapshot.state : proposal.state,
          events: proposal.events,
        }),
      "replay differs at turn " + index,
    );
    check(!host.commit(proposal).replay, "unexpected duplicate turn");
    accepted++;
  }
  check(accepted > 0 && refused > 0, "need a successful turn and a malformed input refusal");
  return samples["turns"].length;
}
