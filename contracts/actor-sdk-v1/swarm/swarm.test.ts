import { expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { buildSwarmPack, packPath } from "../../../tools/build-swarm-pack.ts";
import type { EffectIntent } from "../types.ts";
import { proposeSwarm, type Participant, type SwarmInput, type SwarmState } from "./swarm.ts";

const owner: Participant = { id: "owner", name: "owner", kind: "owner" };
const alpha: Participant = { id: "m1", name: "alpha", kind: "worker" };

class Swarm {
  state: SwarmState | null = null;
  effects: readonly EffectIntent[] = [];
  private version = 0;

  run(input: SwarmInput): SwarmState {
    const { version, state } = this;
    const next = proposeSwarm({ actorId: "swarm:s", version, state }, `op${version}`, input, 1);
    if (next.state === undefined) throw new Error("no state");
    this.version += 1;
    this.effects = next.effects;
    this.state = next.state;
    return next.state;
  }

  add(name: string, member_id: string): SwarmState {
    const agent = { provider: "any", preset: null, model: null };
    const member = { member_id, name, channel: "main", agent, workspace: "branch" };
    return this.run({
      type: "add",
      swarm_id: "sw",
      title: "Swarm",
      members: [{ ...member, write: false, mcp: false, prompt: "Go" }],
      tasks: [{ task_id: `t-${member_id}`, channel: "main", title: "Look", body: "Look" }],
    });
  }

  report(outcome: string, result: { worker_id: string; session_id: string } | null): SwarmState {
    const effectId = this.state?.members.find((member) => member.pending !== null)?.pending
      ?.effect_id;
    const payload = { effectId: effectId ?? "none", kind: "any", outcome, result };
    return this.run({ type: "matrix.effect", payload });
  }

  post(body: string, by = owner): SwarmState {
    return this.run({ type: "post", by, channel: "main", body, mentions: [] });
  }
}

const worker = { worker_id: "w1", session_id: "s1" };

test("a member starts, is woken, works on a task and is stopped", () => {
  const swarm = new Swarm();
  swarm.add("alpha", "m1");
  expect(swarm.effects).toMatchObject([{ class: "unverifiable" }]);
  swarm.post("@alpha hello");
  expect(swarm.effects).toEqual([]);

  expect(swarm.report("applied", worker).members[0]).toMatchObject({
    status: "running",
    ...worker,
  });
  expect(swarm.effects).toMatchObject([
    { class: "unverifiable", payload: { kind: "swarm.wake_member", worker_id: "w1" } },
  ]);
  // One wake at a time.
  swarm.post("@alpha again");
  expect(swarm.effects).toEqual([]);
  swarm.report("applied", null);
  expect(swarm.effects).toHaveLength(1);
  swarm.report("applied", null);
  expect(swarm.effects).toEqual([]);

  swarm.run({ type: "claim", by: alpha, channel: "main" });
  const done = swarm.run({ type: "complete", by: alpha, task_id: "t-m1", summary: "Done" });
  expect(done.tasks[0]).toMatchObject({ status: "completed", claimed_by_name: "alpha" });
  expect(done.messages.at(-1)?.sender_name).toBe("alpha");

  const closed = swarm.run({ type: "close" });
  expect(closed.members[0]?.status).toBe("stopped");
  expect(swarm.effects).toMatchObject([{ class: "idempotent", payload: { kill: true } }]);
});

test("a prompt with an unknown outcome is not proposed again", () => {
  const swarm = new Swarm();
  swarm.add("alpha", "m1");
  swarm.report("applied", worker);
  swarm.post("@alpha hello");
  expect(swarm.report("unknown", null).members[0]).toMatchObject({
    status: "running",
    delivered_seq: 1,
  });
  expect(swarm.effects).toEqual([]);

  swarm.add("beta", "m2");
  expect(swarm.report("unknown", null).members[1]?.status).toBe("failed");
  expect(swarm.effects).toEqual([]);
});

test("members that keep naming each other run out of prompts", () => {
  const swarm = new Swarm();
  swarm.add("alpha", "m1");
  swarm.report("applied", worker);
  let wakes = 0;
  for (let i = 0; i < 150; i += 1) {
    swarm.post("@alpha again");
    if (swarm.effects.length === 0) break;
    wakes += 1;
    swarm.report("applied", null);
  }
  // Each turn, the start included, prompts the worker and its coordinator.
  expect(wakes).toBe(99);
  expect(swarm.add("beta", "m2").results.at(-1)?.error).toBe("swarm_prompt_limit");
});

test("a refusal is remembered, and a member stopped early loses its worker", () => {
  const swarm = new Swarm();
  swarm.add("alpha", "m1");
  expect(swarm.add("alpha", "m2").results.at(-1)?.error).toBe("name_conflict");
  expect(swarm.state?.members).toHaveLength(1);
  swarm.run({ type: "kill", member_id: "m1" });
  expect(swarm.effects).toEqual([]);
  expect(swarm.report("applied", worker).members[0]?.status).toBe("stopped");
  expect(swarm.effects).toMatchObject([{ payload: { kill: true, worker_id: "w1" } }]);
});

test("the checked-in Pack matches its source", async () => {
  expect(readFileSync(packPath, "utf8")).toBe(await buildSwarmPack());
});
