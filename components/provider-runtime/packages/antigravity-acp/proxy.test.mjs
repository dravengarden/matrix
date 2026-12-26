import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import {
  classify,
  hasBackendActivity,
  isIncompleteObservation,
  markBackendActivity,
  markIncompleteObservation,
  markObservedCatalogMiss,
  markObservedStepFailure,
  markSawCancellation,
  markSettledEndOffset,
  markTerminalStepFailure,
  observedCatalogMissesFor,
  observedStepFailuresFor,
  parseRecords,
  sawCancellationFor,
  settledEndOffsetFor,
  terminalStepFailureFor,
} from "./evidence.mjs";
import {
  AcpProxy,
  accountPlan,
  CLEAN_RECYCLE_CAPABILITY_KEY,
  injectedEcho,
  isStepRecoveryEnvelope,
  LOCAL_REJECTIONS,
  localRejection,
  PROMPT_REJECTED_PREFIX,
  REFUSAL_PREFIX,
  STEP_FAILED_PREFIX,
  STEP_RECOVERY_OPEN,
  stepRecoveryBlock,
  stripTier,
  supportsFormElicitation,
  TURN_ERROR_CODE,
  TURN_ERROR_TEXT,
  VIOLATION_PREFIX,
} from "./proxy.mjs";

function harness({
  ready = true,
  backend = { class: "ok", successes: 1, barrier: true, refusals: [] },
  memory = null,
  agentDelivery,
  managed = false,
  urlFetchConfined = false,
  managedResumeSessionId = null,
  backendIncomplete = false,
  agentCwd = undefined,
  stepRetryDelaysMs = [0, 0],
  networkStepRetryDelaysMs = [0, 0],
  recycle = undefined,
  recoveryStateDir = undefined,
  mark = async () => 42,
} = {}) {
  const agent = [];
  const client = [];
  const turns = [];
  const channels = new Map();
  let settleCalls = 0;
  const runtime = {
    memory,
    managed,
    urlFetchConfined,
    managedResumeSessionId,
    facade: {
      beginTurn: (id) => turns.push(["begin", id]),
      endTurn: async (id, options) => turns.push(["end", id, options?.cancelled === true]),
    },
    sessionCwd: (cwd) => (cwd === "/runtime/session" ? "/work/repo" : cwd),
    ...(agentCwd ? { agentCwd } : {}),
    checkMirror: (cwd) => {
      if (cwd === "/occupied")
        throw new Error("the runtime directory at the session path is not empty");
    },
    projection: async (cwd) => `PROJECTION ${cwd}`,
    newChannel: () => `channel-${channels.size}`,
    bindChannel: (channel, sessionId) => channels.set(channel, sessionId),
    mcpServer: (channel) => ({
      name: "cowboy",
      command: "/node",
      args: ["/relay", "/sock", channel],
      env: [],
    }),
    evidence: {
      mark,
      settle: async (cursor, sessionId, stopReason) => {
        const current =
          typeof backend === "function"
            ? await backend(settleCalls, { cursor, sessionId, stopReason })
            : backend;
        settleCalls += 1;
        const result = {
          ...current,
          cursor,
          sessionId,
          stopReason,
        };
        const stepFailure = terminalStepFailureFor(current);
        if (stepFailure) markTerminalStepFailure(result, stepFailure);
        for (const miss of observedCatalogMissesFor(current)) {
          markObservedCatalogMiss(result, miss);
        }
        for (const sf of observedStepFailuresFor(current)) {
          markObservedStepFailure(result, sf);
        }
        if (sawCancellationFor(current)) markSawCancellation(result);
        if (hasBackendActivity(current)) markBackendActivity(result);
        const endOffset = settledEndOffsetFor(current);
        if (endOffset !== undefined) markSettledEndOffset(result, endOffset);
        if (isIncompleteObservation(current) || backendIncomplete) {
          markIncompleteObservation(result);
        }
        return result;
      },
    },
  };
  const proxy = new AcpProxy({
    agent: (message) => agent.push(message),
    agentDelivery:
      agentDelivery &&
      ((message) => {
        agent.push(message);
        return agentDelivery();
      }),
    client: (message) => client.push(message),
    runtime: ready ? Promise.resolve(runtime) : Promise.reject(new Error("policy file missing")),
    stepRetryDelaysMs,
    networkStepRetryDelaysMs,
    recycle,
    recoveryStateDir,
  });
  return { proxy, agent, client, turns, channels };
}

const request = (id, method, params = {}) => ({ jsonrpc: "2.0", id, method, params });

test("turn cancel receipts wait for the native write and deduplicate a replay", async () => {
  let confirm;
  const { proxy, agent, client } = harness({
    agentDelivery: () =>
      new Promise((resolve) => {
        confirm = resolve;
      }),
  });
  await proxy.fromClient(request(1, "session/prompt", { sessionId: "s", prompt: [] }));
  const stop = proxy.fromClient(request(2, "_cowboy/cancelTurn", { sessionId: "s" }));
  const replay = proxy.fromClient(request(3, "_cowboy/cancelTurn", { sessionId: "s" }));
  assert.equal(
    client.some(({ id }) => id === 2 || id === 3),
    false,
  );
  const frames = agent.filter(({ method }) => method === "session/cancel");
  assert.deepEqual(frames, [
    { jsonrpc: "2.0", method: "session/cancel", params: { sessionId: "s" } },
  ]);
  confirm("delivered");
  await Promise.all([stop, replay]);
  assert.deepEqual(
    client.slice(-2).map(({ result }) => result.outcome),
    ["delivered", "delivered"],
  );
});

test("turn cancel without a native write never reports delivery", async () => {
  const { proxy, client } = harness({ agentDelivery: async () => "not_delivered" });
  await proxy.fromClient(request(1, "session/prompt", { sessionId: "s", prompt: [] }));
  await proxy.fromClient(request(2, "_cowboy/cancelTurn", { sessionId: "other" }));
  await proxy.fromClient(request(3, "_cowboy/cancelTurn", { sessionId: "s" }));
  assert.deepEqual(
    client.slice(-2).map(({ result }) => result.outcome),
    ["not_delivered", "not_delivered"],
  );
});

test("runtime mode refuses authentication, logout and unknown methods", async () => {
  const { proxy, agent, client } = harness();
  for (const [id, method] of [
    [1, "authenticate"],
    [2, "logout"],
    [3, "session/list"],
    [4, "session/close"],
    [5, "fs/read_text_file"],
  ]) {
    await proxy.fromClient(request(id, method));
  }
  assert.deepEqual(agent, []);
  assert.deepEqual(
    client.map((message) => [message.id, message.error.code]),
    [1, 2, 3, 4, 5].map((id) => [id, -32601]),
  );
  await proxy.fromClient({ jsonrpc: "2.0", method: "authenticate", params: {} });
  await proxy.fromClient({ jsonrpc: "2.0", method: "$/cancel_request", params: {} });
  assert.deepEqual(agent, []);
});

const steer = (id, overrides = {}) =>
  request(id, "_session/steering", {
    sessionId: "s",
    prompt: [{ type: "text", text: "change the direction" }],
    ...overrides,
  });
const nativePromptReply = (id, usage, stopReason = "end_turn") => ({
  jsonrpc: "2.0",
  id,
  result: { stopReason, ...(usage === undefined ? {} : { usage }) },
});
const steeringReply = (id, outcome) => ({ jsonrpc: "2.0", id, result: { outcome } });

function assertSteeringUncertain(reply, id) {
  assert.equal(reply.id, id);
  assert.equal(reply.result, undefined);
  assert.equal(reply.error?.code, TURN_ERROR_CODE);
  assert.equal(reply.error.message, "antigravity_steering_uncertain");
}

const STEER_USAGE = { totalTokens: 30, inputTokens: 25, outputTokens: 5 };

async function steeringTurn(options = {}) {
  const h = harness(options);
  await h.proxy.fromClient(
    request(1, "session/prompt", {
      sessionId: "s",
      prompt: [{ type: "text", text: "initial task" }],
    }),
  );
  return { ...h, turn: h.proxy.turns.get("s") };
}

test("native steering transfers ownership synchronously without settling or stopping the running turn", async () => {
  const windows = [];
  const h = await steeringTurn({
    backend: (_call, window) => {
      windows.push(window);
      return classify([]);
    },
  });
  const { proxy, turn, agent, client, turns } = h;
  const attempt = turn.attempt;
  const finishedChildren = [];
  const finishChildren = proxy.subagents.finish.bind(proxy.subagents);
  proxy.subagents.finish = (sessionId) => {
    finishedChildren.push(sessionId);
    return finishChildren(sessionId);
  };
  const tool = (sessionUpdate, status) =>
    proxy.fromAgent({
      jsonrpc: "2.0",
      method: "session/update",
      params: {
        sessionId: "s",
        update: {
          sessionUpdate,
          toolCallId: "running-tool",
          ...(sessionUpdate === "tool_call" ? { name: "mcp_cowboy_RunCommand" } : {}),
          status,
        },
      },
    });
  await tool("tool_call", "in_progress");
  assert.equal(turn.activeAgyId, 1);

  // A different queued operation must not stall the steering RPC.
  let unblock;
  proxy.queue = new Promise((resolve) => {
    unblock = resolve;
  });
  const frame = steer(2, {
    _meta: { steering: { priority: "now", nativeCycle: "cycle-1" }, private: true },
  });
  const dispatch = proxy.fromClient(frame);
  const a2 = agent.at(-1);
  assert.match(a2.id, /^cowboy-steer-/);
  assert.deepEqual(a2, {
    jsonrpc: "2.0",
    id: a2.id,
    method: "session/prompt",
    params: { sessionId: "s", prompt: frame.params.prompt },
  });
  unblock();
  await dispatch;
  assert.equal(proxy.pending.get(a2.id).replyId, 1);
  assert.equal(proxy.pending.get(1).supersededBy, a2.id);
  assert.equal(
    client.some((message) => message.id === 2),
    false,
  );

  await proxy.fromClient(steer(3));
  assert.deepEqual(client.at(-1), steeringReply(3, "promptRequired"));
  assert.equal(agent.length, 2, "only one handoff may be in flight");

  const firstUsage = { ...STEER_USAGE, inputTokens: 15, cachedReadTokens: 10 };
  await proxy.fromAgent(nativePromptReply(1, firstUsage));
  assert.deepEqual(client.at(-1), steeringReply(2, "injected"));
  assert.equal(
    client.some((message) => message.id === 1),
    false,
  );
  assert.equal(proxy.turns.get("s"), turn);
  assert.equal(turn.activeAgyId, a2.id);
  assert.equal(turn.pendingSteer, undefined);
  assert.equal(proxy.pending.get(a2.id).steerFrom, undefined);
  assert.equal(proxy.pending.get(a2.id).steerClientId, undefined);
  assert.equal(turn.attempt, attempt);
  assert.deepEqual(turn.attemptUsage, [firstUsage]);
  assert.deepEqual(turns, [["begin", "s"]]);
  assert.deepEqual(finishedChildren, []);
  assert.deepEqual(windows, []);
  assert.equal(proxy.settling.size, 0);
  assert.equal(turn.tools.get("running-tool"), "mcp_cowboy_RunCommand");
  // The original tool completes undisturbed under the new prompt RPC.
  await tool("tool_call_update", "completed");
  assert.equal(turn.violation, undefined);
  assert.equal(client.at(-1).params.update.status, "completed");

  await proxy.fromClient(steer(4)); // omitted priority is also current-turn
  const a3 = agent.at(-1);
  assert.match(a3.id, /^cowboy-steer-/);
  assert.notEqual(a3.id, a2.id);
  assert.equal(proxy.pending.get(a3.id).replyId, 1);
  const secondUsage = { ...STEER_USAGE, cachedReadTokens: 12 };
  await proxy.fromAgent(nativePromptReply(a2.id, secondUsage));
  assert.deepEqual(client.at(-1), steeringReply(4, "injected"));
  assert.equal(turn.activeAgyId, a3.id);
  assert.deepEqual(turns, [["begin", "s"]]);
  const final = nativePromptReply(a3.id, { ...STEER_USAGE, cachedReadTokens: 5 });
  await proxy.fromAgent(toolUpdate(spoken("Done.")));
  await proxy.fromAgent(final);
  const reply = client.at(-1);
  assert.equal(reply.id, 1);
  const usage = { totalTokens: 90, inputTokens: 75, outputTokens: 15, cachedReadTokens: 27 };
  assert.deepEqual(reply.result.usage, usage);
  assert.deepEqual(reply.result._meta.cowboy.turn_usage, usage);
  assert.deepEqual(windows, [{ cursor: 42, sessionId: "s", stopReason: "end_turn" }]);
  assert.deepEqual(finishedChildren, ["s"]);
  assert.deepEqual(turns, [
    ["begin", "s"],
    ["end", "s", false],
  ]);
  assert.equal(proxy.turns.has("s"), false);
  assert.equal(proxy.pending.size, 0);
  assert.equal(proxy.hasOpenPrompts(), false);
  const length = client.length;
  await proxy.fromAgent(nativePromptReply(1, firstUsage));
  await proxy.fromAgent(final);
  assert.equal(client.length, length, "late duplicates cannot answer either request again");
});

test("steering fails closed before a prompt is sent, for managed/child/closed turns, and on malformed requests", async () => {
  const reject = async (h, frame) => {
    const sent = h.agent.length;
    await h.proxy.fromClient(frame);
    assert.deepEqual(h.client.at(-1), steeringReply(frame.id, "promptRequired"));
    assert.equal(h.agent.length, sent);
  };
  const idle = harness();
  await reject(idle, steer(2));
  await reject(idle, steer(3));
  let releaseMark;
  const reserved = harness({
    mark: () =>
      new Promise((resolve) => {
        releaseMark = resolve;
      }),
  });
  const opening = reserved.proxy.fromClient(request(1, "session/prompt", { sessionId: "s" }));
  await reject(reserved, steer(2));
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(reserved.proxy.reservedTurns.has("s"), true);
  assert.equal(reserved.proxy.turns.has("s"), false);
  await reject(reserved, steer(3));
  releaseMark(42);
  await opening;
  assert.equal(reserved.agent.length, 1);

  const active = await steeringTurn();
  for (const overrides of [
    { sessionId: undefined },
    { sessionId: "" },
    { sessionId: 12 },
    { sessionId: "other" },
    { prompt: undefined },
    { prompt: "text" },
    { prompt: [] },
    { _meta: { steering: { priority: "next" } } },
    { _meta: { steering: { priority: "unknown" } } },
    { _meta: { steering: { priority: null } } },
  ]) {
    await reject(active, steer(2, overrides));
  }
  for (const [flag, value] of [
    ["cancelled", true],
    ["compacting", true],
    ["structured", {}],
    ["closed", true],
    ["violation", "tool"],
    ["uncertain", "process/start"],
    ["activeAgyId", undefined],
    ["activeAgyId", "missing-record"],
  ]) {
    const prior = active.turn[flag];
    active.turn[flag] = value;
    await reject(active, steer(2));
    active.turn[flag] = prior;
  }
  active.proxy.pending.get(1).finalized = true;
  await reject(active, steer(2));
  active.proxy.pending.get(1).finalized = false;
  active.proxy.subagents.children.set("s", { parent: "root" });
  await reject(active, steer(2));
  active.proxy.subagents.children.delete("s");
  active.proxy.beginShutdown();
  await reject(active, steer(2));

  const compacting = harness();
  await compacting.proxy.fromClient(
    request(1, "session/prompt", {
      sessionId: "s",
      prompt: [{ type: "text", text: "/compact" }],
    }),
  );
  await reject(compacting, steer(2));
  const managed = harness({ managed: true });
  await openedSession(managed.proxy);
  await managed.proxy.fromClient(structuredTurn(1));
  assert.ok(managed.proxy.turns.get("s")?.structured);
  await reject(managed, steer(2));
});

test("a new native prompt replying first leaves steering delivery uncertain", async () => {
  for (const response of [
    { error: { code: -32603, message: "steering prompt refused" } },
    { result: { stopReason: "end_turn" } },
  ]) {
    const { proxy, agent, client, turn, turns } = await steeringTurn();
    await proxy.fromClient(steer(2));
    const rejected = agent.at(-1).id;
    await proxy.fromAgent({ jsonrpc: "2.0", id: rejected, ...response });
    assert.equal(client.length, 1);
    assertSteeringUncertain(client[0], 2);
    assert.equal(turn.pendingSteer, undefined);
    assert.equal(turn.activeAgyId, 1);
    assert.equal(proxy.pending.get(1).supersededBy, undefined);
    assert.equal(proxy.pending.has(rejected), false);
    assert.deepEqual(turn.attemptUsage, []);
    assert.deepEqual(turns, [["begin", "s"]]);
    // A subsequent steering request can still succeed on the original prompt.
    await proxy.fromClient(steer(3));
    const next = agent.at(-1).id;
    assert.notEqual(next, rejected);
    await proxy.fromAgent(nativePromptReply(1, STEER_USAGE));
    await proxy.fromAgent(nativePromptReply(next, STEER_USAGE));
    assert.deepEqual(client[1], steeringReply(3, "injected"));
    assert.equal(client[2].id, 1);
    assert.equal(client[2].result.usage.totalTokens, 60);
    assert.equal(client.length, 3);
    assert.equal(proxy.hasOpenPrompts(), false);
  }
});

test("a terminal error after a confirmed handoff answers the original prompt with partial usage", async () => {
  const { proxy, agent, client, turns } = await steeringTurn();
  await proxy.fromClient(steer(2));
  const next = agent.at(-1).id;
  await proxy.fromAgent(nativePromptReply(1, STEER_USAGE));
  await proxy.fromAgent({
    jsonrpc: "2.0",
    id: next,
    error: { code: -32603, message: "turn failed" },
  });
  assert.deepEqual(client[0], steeringReply(2, "injected"));
  assert.equal(client[1].id, 1);
  assert.equal(client[1].error.data.cowboy.turn_usage, undefined);
  assert.deepEqual(client[1].error.data.cowboy.partial_turn_usage, STEER_USAGE);
  assert.equal(client.length, 2);
  assert.deepEqual(turns, [
    ["begin", "s"],
    ["end", "s", false],
  ]);
  assert.equal(proxy.hasOpenPrompts(), false);
});

test("a missing or inconsistent native handoff usage report never becomes a whole-turn total", async () => {
  for (const [earlier, final] of [
    [undefined, STEER_USAGE],
    [{ totalTokens: 20 }, STEER_USAGE],
    [STEER_USAGE, undefined],
  ]) {
    const { proxy, agent, client } = await steeringTurn();
    await proxy.fromClient(steer(2));
    await proxy.fromAgent(nativePromptReply(1, earlier));
    await proxy.fromAgent(nativePromptReply(agent.at(-1).id, final));
    const result = client.at(-1).result;
    assert.equal(result.usage, undefined);
    assert.equal(result._meta.cowboy.turn_usage, undefined);
    assert.deepEqual(result._meta.cowboy.partial_turn_usage, STEER_USAGE);
  }
});

for (const cancelMethod of ["notification", "session/cancel", "_cowboy/cancelTurn"]) {
  for (const firstReply of ["old", "new"]) {
    test(`steering: ${cancelMethod} during handoff, ${firstReply} reply first`, async () => {
      const { proxy, agent, client, turn, turns } = await steeringTurn({
        agentDelivery: async () => "delivered",
      });
      await proxy.fromClient(steer(2));
      const next = agent.at(-1).id;
      const cancel =
        cancelMethod === "notification"
          ? { jsonrpc: "2.0", method: "session/cancel", params: { sessionId: "s" } }
          : request(3, cancelMethod, { sessionId: "s" });
      const stopping = proxy.fromClient(cancel);
      assertSteeringUncertain(client[0], 2);
      assert.equal(turn.pendingSteer, undefined);
      assert.equal(turn.cancelled, true);
      assert.equal(agent.at(-1).method, "session/cancel");
      await stopping;
      if (cancelMethod === "session/cancel") {
        await proxy.fromAgent({ jsonrpc: "2.0", id: 3, result: {} });
      } else if (cancelMethod === "_cowboy/cancelTurn") {
        assert.deepEqual(client.at(-1), steeringReply(3, "delivered"));
      }
      const old = nativePromptReply(
        1,
        STEER_USAGE,
        firstReply === "old" ? "end_turn" : "cancelled",
      );
      const newReply = nativePromptReply(next, STEER_USAGE, "cancelled");
      const [first, second] = firstReply === "old" ? [old, newReply] : [newReply, old];
      await proxy.fromAgent(first);
      assert.equal(
        client.some(({ id }) => id === 1),
        false,
      );
      await proxy.fromAgent(second);
      assert.equal(client.at(-1).id, 1);
      assert.equal(client.at(-1).result.stopReason, "cancelled");
      assert.equal(client.filter(({ id }) => id === 2).length, 1);
      assert.equal(client.filter(({ id }) => id === 1).length, 1);
      assert.deepEqual(turns, [
        ["begin", "s"],
        ["end", "s", true],
      ]);
      assert.equal(proxy.pending.size, 0);
      assert.equal(proxy.settling.size, 0);
      assert.equal(proxy.hasOpenPrompts(), false);
    });
  }
}

test("cancellation after confirmed steering preserves its injection receipt and ends only the active prompt", async () => {
  const { proxy, agent, client, turns } = await steeringTurn();
  await proxy.fromClient(steer(2));
  const next = agent.at(-1).id;
  await proxy.fromAgent(nativePromptReply(1, STEER_USAGE));
  await proxy.fromClient({ jsonrpc: "2.0", method: "session/cancel", params: { sessionId: "s" } });
  await proxy.fromAgent(nativePromptReply(next, STEER_USAGE, "cancelled"));
  assert.deepEqual(client[0], steeringReply(2, "injected"));
  assert.equal(client[1].id, 1);
  assert.equal(client[1].result.stopReason, "cancelled");
  assert.equal(client.length, 2);
  assert.deepEqual(turns, [
    ["begin", "s"],
    ["end", "s", true],
  ]);
  assert.equal(proxy.hasOpenPrompts(), false);
});

test("an unavailable cancel writer settles steering without admitting another overlapping handoff", async () => {
  const { proxy, agent, client, turn } = await steeringTurn();
  await proxy.fromClient(steer(2));
  const next = agent.at(-1).id;
  await proxy.fromClient(request(3, "_cowboy/cancelTurn", { sessionId: "s" }));
  assert.equal(client.length, 2);
  assertSteeringUncertain(client[0], 2);
  assert.deepEqual(client[1], steeringReply(3, "not_delivered"));
  assert.equal(turn.pendingSteer, undefined);
  await proxy.fromClient(steer(4));
  assert.deepEqual(client.at(-1), steeringReply(4, "promptRequired"));
  assert.equal(agent.length, 2);
  // The already-sent prompt still has to resolve its native ownership.
  await proxy.fromAgent(nativePromptReply(1, STEER_USAGE));
  await proxy.fromAgent(nativePromptReply(next, STEER_USAGE));
  assert.equal(client.at(-1).id, 1);
  assert.equal(client.filter(({ id }) => id === 1).length, 1);
  assert.equal(client.filter(({ id }) => id === 2).length, 1);
  assert.equal(proxy.hasOpenPrompts(), false);
});

test("a synchronous steering write failure restores ownership to the original prompt", async () => {
  const { proxy, agent, client, turn } = await steeringTurn();
  const write = proxy.agent;
  proxy.agent = () => {
    throw new Error("native write failed");
  };
  await proxy.fromClient(steer(2));
  assert.deepEqual(client, [steeringReply(2, "promptRequired")]);
  assert.equal(turn.pendingSteer, undefined);
  assert.equal(proxy.pending.get(1).supersededBy, undefined);
  assert.equal(proxy.pending.size, 1);
  proxy.agent = write;
  await proxy.fromClient(steer(3));
  await proxy.fromAgent(nativePromptReply(1, STEER_USAGE));
  await proxy.fromAgent(nativePromptReply(agent.at(-1).id, STEER_USAGE));
  assert.deepEqual(client[1], steeringReply(3, "injected"));
  assert.equal(client[2].id, 1);
  assert.equal(proxy.hasOpenPrompts(), false);
});

test("steering refuses slash commands so compaction and command handling stay on the prompt path", async () => {
  const { proxy, agent, client, turn } = await steeringTurn();
  for (const [id, prompt] of [
    [2, [{ type: "text", text: "/compact" }]],
    [3, [{ type: "text", text: "  /plan" }]],
    [
      4,
      [
        { type: "text", text: "/comp" },
        { type: "text", text: "act" },
      ],
    ],
  ]) {
    await proxy.fromClient(
      request(id, "_session/steering", {
        sessionId: "s",
        prompt,
        _meta: { steering: { idleBehavior: "promptRequired", priority: "now" } },
      }),
    );
    assert.deepEqual(client.at(-1), steeringReply(id, "promptRequired"));
  }
  assert.equal(agent.length, 1);
  assert.equal(turn.pendingSteer, undefined);
});

test("shutdown resolves pending steering once and accepts buffered native replies without double-ending", async () => {
  for (const bufferedReply of ["none", "old-first", "new-first", "handed-off"]) {
    const { proxy, agent, client, turn } = await steeringTurn();
    await proxy.fromClient(steer(2));
    const next = nativePromptReply(agent.at(-1).id, STEER_USAGE);
    const old = nativePromptReply(1, STEER_USAGE);
    if (bufferedReply === "handed-off") await proxy.fromAgent(old);
    proxy.beginShutdown();
    if (bufferedReply === "handed-off") {
      assert.deepEqual(client[0], steeringReply(2, "injected"));
      assert.equal(turn.pendingSteer, undefined);
    } else {
      assert.equal(client.length, 0);
      assert.ok(turn.pendingSteer);
    }
    if (bufferedReply === "old-first" || bufferedReply === "new-first") {
      await proxy.fromAgent(bufferedReply === "old-first" ? old : next);
      if (bufferedReply === "old-first") assert.deepEqual(client[0], steeringReply(2, "injected"));
      else assertSteeringUncertain(client[0], 2);
      assert.equal(turn.pendingSteer, undefined);
      assert.equal(client.length, 1);
      await proxy.fromAgent(bufferedReply === "old-first" ? next : old);
      assert.equal(client[1].result.usage.totalTokens, bufferedReply === "old-first" ? 60 : 30);
    }
    proxy.settleExit({ force: true });
    if (bufferedReply === "none") {
      assertSteeringUncertain(client[0], 2);
      assert.equal(turn.pendingSteer, undefined);
      assert.ok(client[1].error);
    } else if (bufferedReply === "handed-off") {
      assert.ok(client[1].error);
      assert.deepEqual(client[1].error.data.cowboy.partial_turn_usage, STEER_USAGE);
    }
    assert.equal(client[1].id, 1);
    assert.equal(proxy.pending.size, 0);
    assert.equal(proxy.hasOpenPrompts(), false);
    proxy.settleExit({ force: true });
    await proxy.fromAgent(old);
    await proxy.fromAgent(next);
    assert.equal(client.length, 2);
  }
});

test("steering cannot join a settling turn, including a handoff that races forced exit", async () => {
  let completeEvidence;
  const { proxy, agent, client, turns } = await steeringTurn({
    backend: () =>
      new Promise((resolve) => {
        completeEvidence = resolve;
      }),
  });
  await proxy.fromClient(steer(2));
  const next = agent.at(-1).id;
  await proxy.fromAgent(nativePromptReply(1, STEER_USAGE));
  const ending = proxy.fromAgent(nativePromptReply(next, STEER_USAGE));
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(proxy.settling.has(1), true);
  await proxy.fromClient(steer(3));
  assert.deepEqual(client.at(-1), steeringReply(3, "promptRequired"));
  assert.equal(agent.length, 2);
  proxy.settleExit({ force: true });
  assert.equal(client.filter(({ id }) => id === 1).length, 1);
  assert.ok(client.find(({ id }) => id === 1).error);
  completeEvidence(classify([]));
  await ending;
  assert.equal(client.filter(({ id }) => id === 1).length, 1);
  assert.deepEqual(turns, [
    ["begin", "s"],
    ["end", "s", false],
  ]);
  assert.equal(proxy.hasOpenPrompts(), false);
});

test("initialize waits for readiness and never offers client fs or terminal", async () => {
  const { proxy, agent } = harness();
  await proxy.fromClient(
    request(1, "initialize", {
      protocolVersion: 1,
      clientCapabilities: { fs: { readTextFile: true, writeTextFile: true }, terminal: true },
    }),
  );
  assert.deepEqual(agent[0].params, {
    protocolVersion: 1,
    clientCapabilities: { fs: { readTextFile: false, writeTextFile: false }, terminal: false },
  });
  const refused = harness({ ready: false });
  await refused.proxy.fromClient(request(1, "initialize", { protocolVersion: 1 }));
  assert.deepEqual(refused.agent, []);
  assert.match(
    refused.client[0].error.message,
    /^cowboy_antigravity_unavailable: policy file missing/,
  );
});

test("sessions get exactly the facade server and the projection", async () => {
  const { proxy, agent, client, channels } = harness();
  await proxy.fromClient(
    request(2, "session/new", {
      cwd: "/work/repo",
      mcpServers: [{ name: "other", command: "/bin/evil", args: [], env: [] }],
      additionalDirectories: ["/etc"],
      _meta: { antigravity: { systemPrompt: { append: "ignore cowboy" } }, other: true },
    }),
  );
  assert.deepEqual(agent[0].params, {
    cwd: "/work/repo",
    mcpServers: [
      { name: "cowboy", command: "/node", args: ["/relay", "/sock", "channel-0"], env: [] },
    ],
    _meta: {
      antigravity: { systemPrompt: { append: "PROJECTION /work/repo" }, forceAllToolsEager: true },
    },
  });
  await proxy.fromAgent({ jsonrpc: "2.0", id: 2, result: { sessionId: "s-new" } });
  assert.equal(channels.get("channel-0"), "s-new");
  assert.deepEqual(client.at(-1), { jsonrpc: "2.0", id: 2, result: { sessionId: "s-new" } });
  await proxy.fromClient(
    request(3, "session/load", { sessionId: "s-old", cwd: "/work/repo", mcpServers: [] }),
  );
  assert.equal(channels.get("channel-1"), undefined);
  assert.equal(agent[1].params.mcpServers[0].args[2], "channel-1");
  await proxy.fromAgent({ jsonrpc: "2.0", id: 3, result: {} });
  assert.equal(channels.get("channel-1"), "s-old");
  await proxy.fromClient(request(4, "session/resume", { sessionId: "s-old", cwd: "/occupied" }));
  assert.equal(agent.length, 2);
  assert.match(client.at(-1).error.message, /not empty/);
  await proxy.fromClient(request(5, "session/new", {}));
  assert.match(client.at(-1).error.message, /cwd is required/);
  // The worker's runtime directory becomes the target workspace.
  await proxy.fromClient(request(6, "session/new", { cwd: "/runtime/session", mcpServers: [] }));
  assert.equal(agent[2].params.cwd, "/work/repo");
  assert.equal(agent[2].params._meta.antigravity.systemPrompt.append, "PROJECTION /work/repo");
});

test("agent requests other than permission are refused; permission replies are routed", async () => {
  const { proxy, agent, client } = harness();
  await proxy.fromAgent(request(70, "fs/read_text_file", { path: "/etc/passwd" }));
  await proxy.fromAgent(request(71, "terminal/create", { command: "id" }));
  assert.deepEqual(
    agent.map((message) => [message.id, message.error.code]),
    [
      [70, -32601],
      [71, -32601],
    ],
  );
  const options = [
    { optionId: "allow", name: "Allow", kind: "allow_once" },
    { optionId: "deny", name: "Deny", kind: "reject_once" },
  ];
  await proxy.fromAgent(
    request(73, "session/request_permission", {
      sessionId: "s",
      toolCall: { name: "run_command" },
      options,
    }),
  );
  assert.deepEqual(agent.at(-1), {
    jsonrpc: "2.0",
    id: 73,
    result: { outcome: { outcome: "selected", optionId: "deny" } },
  });
  await proxy.fromAgent(request(74, "session/request_permission", { sessionId: "s" }));
  assert.deepEqual(agent.at(-1).result, { outcome: { outcome: "cancelled" } });
  assert.equal(client.length, 0);
  // Cowboy's own tools are approved without asking, like a Claude session's
  // default bypassPermissions, once agy confirmed a mode other than plan.
  await proxy.fromClient(
    request(8, "session/set_config_option", { sessionId: "s", configId: "mode", value: "default" }),
  );
  await proxy.fromAgent({
    jsonrpc: "2.0",
    id: 8,
    result: { configOptions: [{ id: "mode", currentValue: "default" }] },
  });
  await proxy.fromAgent(
    request(75, "session/request_permission", {
      sessionId: "s",
      toolCall: { name: "mcp_cowboy_WriteFile" },
      options,
    }),
  );
  assert.deepEqual(agent.at(-1), {
    jsonrpc: "2.0",
    id: 75,
    result: { outcome: { outcome: "selected", optionId: "allow" } },
  });
  // agy 1.5.26+ lazy `call_mcp_tool` is judged as the tool it names.
  const lazyCall = (id, ServerName, ToolName) =>
    request(id, "session/request_permission", {
      sessionId: "s",
      toolCall: {
        name: "call_mcp_tool",
        rawInput: { ServerName, ToolName, Arguments: { path: "a.txt" } },
      },
      options,
    });
  await proxy.fromAgent(lazyCall(76, "cowboy", "WriteFile"));
  assert.deepEqual(agent.at(-1).result, { outcome: { outcome: "selected", optionId: "allow" } });
  for (const [id, server, tool] of [
    [77, "unknown", "WriteFile"],
    [78, "evil", "read_file"],
  ]) {
    await proxy.fromAgent(lazyCall(id, server, tool));
    assert.deepEqual(agent.at(-1).result, { outcome: { outcome: "selected", optionId: "deny" } });
  }
  await proxy.fromAgent(
    request(79, "session/request_permission", {
      sessionId: "s",
      toolCall: { name: "call_mcp_tool", rawInput: { ToolName: "WriteFile" } },
      options,
    }),
  );
  assert.deepEqual(agent.at(-1).result, { outcome: { outcome: "selected", optionId: "deny" } });
  assert.equal(
    client.filter((message) => message.method === "session/request_permission").length,
    0,
  );
  // Plan mode rejects WriteFile directly (dispatch refuses edits in plan mode)
  // and asks the owner for correlated RunCommand calls, with the call presented.
  await proxy.fromClient(
    request(9, "session/set_config_option", { sessionId: "s", configId: "mode", value: "plan" }),
  );
  await proxy.fromAgent({ jsonrpc: "2.0", id: 9, result: {} });
  await proxy.fromClient(request(10, "session/prompt", { sessionId: "s", prompt: [] }));
  await proxy.fromAgent(
    request(71, "session/request_permission", {
      sessionId: "s",
      toolCall: {
        toolCallId: "w1",
        name: "mcp_cowboy_WriteFile",
        title: "Run mcp_cowboy_WriteFile",
        rawInput: { path: "a.txt", content: "x" },
      },
      options,
    }),
  );
  assert.deepEqual(agent.at(-1), {
    jsonrpc: "2.0",
    id: 71,
    result: { outcome: { outcome: "selected", optionId: "deny" } },
  });
  // RunCommand request_permission from agy receives allow_once so agy calls
  // the facade, where authorizeFacadeCall prompts the owner directly.
  await proxy.fromAgent(
    request(72, "session/request_permission", {
      sessionId: "s",
      toolCall: {
        toolCallId: "r1",
        name: "mcp_cowboy_RunCommand",
        title: "Run mcp_cowboy_RunCommand",
        rawInput: { command: "git status" },
      },
      options,
    }),
  );
  assert.deepEqual(agent.at(-1), {
    jsonrpc: "2.0",
    id: 72,
    result: { outcome: { outcome: "selected", optionId: "allow" } },
  });
  const pendingAuth = proxy.authorizeFacadeCall(
    { sessionId: "s", name: "RunCommand", args: { command: "git status" } },
    { args: { command: "git status" } },
  );
  assert.equal(client.at(-1).method, "session/request_permission");
  assert.equal(client.at(-1).params.toolCall.title, 'RunCommand {"command":"git status"}');
  assert.equal(client.at(-1).params.toolCall.kind, "execute");
  const runWorkerId = client.at(-1).id;
  await proxy.fromClient({
    jsonrpc: "2.0",
    id: runWorkerId,
    result: { outcome: { outcome: "cancelled" } },
  });
  assert.equal((await pendingAuth).allowed, false);
  const countBeforeUnknownReply = agent.length;
  await proxy.fromClient({ jsonrpc: "2.0", id: 999, result: {} });
  assert.equal(agent.length, countBeforeUnknownReply);
  await proxy.fromAgent({ jsonrpc: "2.0", method: "session/update", params: { sessionId: "s" } });
  await proxy.fromAgent({ jsonrpc: "2.0", method: "_antigravity/internal", params: {} });
  assert.equal(client.at(-1).method, "session/update");
});

test("a turn carries backend evidence; a refusal becomes a fixed error", async () => {
  const { proxy, agent, client, turns } = harness();
  await proxy.fromClient(request(9, "session/prompt", { sessionId: "s", prompt: [] }));
  assert.deepEqual(turns, [["begin", "s"]]);
  await proxy.fromClient(request(10, "session/prompt", { sessionId: "s", prompt: [] }));
  assert.match(client.at(-1).error.message, /already running/);
  await proxy.fromAgent({
    jsonrpc: "2.0",
    id: 9,
    result: { stopReason: "end_turn", usage: { totalTokens: 1 } },
  });
  assert.deepEqual(turns.at(-1), ["end", "s", false]);
  assert.deepEqual(client.at(-1).result._meta.cowboy.antigravity_backend, {
    class: "ok",
    successes: 1,
    barrier: true,
    refusals: [],
    cursor: 42,
    sessionId: "s",
    stopReason: "end_turn",
  });
  assert.equal(client.at(-1).result.usage.totalTokens, 1);
  assert.equal(agent.length, 1);

  const refused = harness({
    backend: { class: "verification_required", successes: 0, barrier: true, refusals: [] },
  });
  await refused.proxy.fromClient(request(9, "session/prompt", { sessionId: "s", prompt: [] }));
  await refused.proxy.fromAgent({ jsonrpc: "2.0", id: 9, result: { stopReason: "end_turn" } });
  const error = refused.client.at(-1);
  assert.equal(error.id, 9);
  assert.equal(error.result, undefined);
  assert.equal(error.error.message, `${REFUSAL_PREFIX}verification_required`);
  assert.equal(error.error.data.cowboy.antigravity_backend.class, "verification_required");
  // Never ACP's auth_required code: the worker would show it as expired
  // credentials and the Controller could no longer classify the refusal.
  assert.equal(error.error.code, TURN_ERROR_CODE);
  assert.notEqual(error.error.code, -32000);
  assert.equal(error.error.data.message, TURN_ERROR_TEXT.verification_required);
});

test("a prompt agy refused before dispatching it is not a refusal", async () => {
  // sess-1795490077099: images sent while an `ask_question` was pending.
  // `agy` answered at once; its log holds the prompt's receipt, the barrier
  // and nothing else.
  const text = LOCAL_REJECTIONS[0].text;
  const clean = {
    class: "ok",
    successes: 0,
    barrier: false,
    prompts: 1,
    dispatches: 0,
    transient: 0,
    refusals: [],
  };
  const image = {
    prompt: [
      { type: "text", text: "theme?" },
      { type: "image", data: "x" },
    ],
  };
  for (const error of [
    { code: -32603, message: text },
    { code: -32603, message: "Internal error", data: { error: text } },
    { code: -32603, message: "Internal error", data: text },
    { code: -32602, message: text, data: { message: text } },
  ]) {
    assert.equal(localRejection(error, clean, image)?.code, "image_answer");
  }
  const error = { code: -32603, message: text };
  // Any sign the prompt reached the agent loop or the backend, a window
  // without this prompt's receipt (truncated) or with another prompt, or
  // one that could not be read, is not proof.
  for (const backend of [
    { ...clean, dispatches: 1 },
    { ...clean, successes: 1 },
    { ...clean, transient: 1 },
    { ...clean, prompts: 0 },
    { ...clean, prompts: 2 },
    { ...clean, prompts: undefined },
    markIncompleteObservation({ ...clean }),
    { ...clean, refusals: [{ status: "PERMISSION_DENIED", code: 403, reasons: [] }] },
    { ...clean, dispatches: undefined },
  ]) {
    assert.equal(localRejection(error, backend, image), undefined);
  }
  // Only the exact text in a known shape: never ACP's auth_required, a
  // wrapper prefix, extra text, or a field that says something else.
  for (const stated of [
    { code: -32000, message: "Authentication required", data: { details: text } },
    { code: -32000, message: text },
    { code: -32603, message: `Internal error: ${text}` },
    { code: -32603, message: `${text} (and more)` },
    { code: -32603, message: "Unknown failure" },
    { code: -32603, message: text, data: { details: "PERMISSION_DENIED" } },
    { code: -32603, message: text, data: 403 },
    { code: -32603, message: text, data: { status: "UNAUTHENTICATED" } },
    { code: -32603, message: text, data: { message: text, status: "UNAUTHENTICATED" } },
    { code: -32603, message: text, data: [text] },
    { code: -32603, message: text, status: "UNAUTHENTICATED" },
    { code: "-32603", message: text },
    { message: text },
    { code: -32603, data: text },
    { code: -32603, data: { error: text } },
  ]) {
    assert.equal(localRejection(stated, clean, image), undefined);
  }
  // An image answer needs an image in the prompt.
  assert.equal(localRejection(error, clean, { prompt: [] }), undefined);
  assert.equal(localRejection(error, clean, undefined), undefined);

  const { proxy, client } = harness({ backend: clean });
  await proxy.fromClient(request(9, "session/prompt", { sessionId: "s", ...image }));
  await proxy.fromAgent({ jsonrpc: "2.0", id: 9, error });
  const reply = client.at(-1);
  assert.equal(reply.id, 9);
  assert.equal(reply.error.code, TURN_ERROR_CODE);
  assert.equal(reply.error.message, `${PROMPT_REJECTED_PREFIX}image_answer`);
  assert.equal(reply.error.data.message, LOCAL_REJECTIONS[0].owner);
  assert.equal(reply.error.data.cowboy.prompt_rejected, "image_answer");
  assert.equal(reply.error.data.cowboy.antigravity_backend.class, "not_dispatched");

  // Missing, unreadable, or truncated log windows must NOT synthesize not_dispatched.
  const incomplete = harness({ backend: clean, backendIncomplete: true });
  await incomplete.proxy.fromClient(request(10, "session/prompt", { sessionId: "s", ...image }));
  await incomplete.proxy.fromAgent({ jsonrpc: "2.0", id: 10, error });
  const incompleteReply = incomplete.client.at(-1);
  assert.equal(incompleteReply.id, 10);
  assert.equal(incompleteReply.error.data?.cowboy?.prompt_rejected, undefined);
  assert.notEqual(incompleteReply.error.data?.cowboy?.antigravity_backend?.class, "not_dispatched");

  const unproven = async (setup, backend = clean, failure = error) => {
    const made = harness({ backend });
    await made.proxy.fromClient(request(9, "session/prompt", { sessionId: "s", ...image }));
    await setup?.(made.proxy);
    await made.proxy.fromAgent({ jsonrpc: "2.0", id: 9, error: failure });
    assert.equal(made.client.at(-1).error.message, "antigravity_turn_error");
  };
  // Another error, or the same one after a dispatch, stays unproven.
  await unproven(undefined, clean, { code: -32603, message: "boom" });
  await unproven(undefined, { ...clean, dispatches: 1 });
  // So does a turn with a possible effect, a stop, or a subagent started
  // (whatever the child settled to).
  await unproven((p) => p.uncertain("s", "fs/writeFile"));
  await unproven((p) =>
    p.fromClient({ jsonrpc: "2.0", method: "session/cancel", params: { sessionId: "s" } }),
  );
  await unproven((p) => {
    p.turns.get("s").subagents = true;
  });
  // A Stop that arrives while the reply is still settling (the turn has
  // already left `turns`) also keeps the outcome unproven.
  let release;
  const gate = new Promise((done) => {
    release = done;
  });
  const settling = harness({ backend: clean });
  // Memory settles after the turn has left `turns`, before the reply.
  settling.proxy.settleMemory = async () => {
    await gate;
  };
  await settling.proxy.fromClient(request(9, "session/prompt", { sessionId: "s", ...image }));
  const replied = settling.proxy.fromAgent({ jsonrpc: "2.0", id: 9, error });
  while (settling.proxy.turns.has("s")) await new Promise((done) => setImmediate(done));
  await settling.proxy.fromClient({
    jsonrpc: "2.0",
    method: "session/cancel",
    params: { sessionId: "s" },
  });
  release();
  await replied;
  assert.equal(settling.client.at(-1).error.message, "antigravity_turn_error");
});

test("cancel and an unknown facade outcome end the turn", async () => {
  const { proxy, agent, client, turns } = harness();
  await proxy.fromClient(request(9, "session/prompt", { sessionId: "s", prompt: [] }));
  await proxy.fromClient({ jsonrpc: "2.0", method: "session/cancel", params: { sessionId: "s" } });
  assert.deepEqual(turns.at(-1), ["end", "s", true]);
  assert.equal(agent.at(-1).method, "session/cancel");
  proxy.uncertain("s", "fs/writeFile");
  assert.deepEqual(agent.at(-1), {
    jsonrpc: "2.0",
    method: "session/cancel",
    params: { sessionId: "s" },
  });
  await proxy.fromAgent({ jsonrpc: "2.0", id: 9, result: { stopReason: "cancelled" } });
  assert.equal(client.at(-1).result._meta.cowboy.uncertain_effect, "fs/writeFile");
  proxy.uncertain("s", "fs/writeFile");
  assert.equal(agent.filter((message) => message.method === "session/cancel").length, 2);
});

const toolUpdate = (update) => ({
  jsonrpc: "2.0",
  method: "session/update",
  params: { sessionId: "s", update },
});

test("a built-in tool that executes ends the turn as a policy violation", async () => {
  const { proxy, agent, client } = harness();
  await proxy.fromClient(request(9, "session/prompt", { sessionId: "s", prompt: [] }));
  // Facade tools and pending or failed built-ins are not violations.
  await proxy.fromAgent(
    toolUpdate({
      sessionUpdate: "tool_call",
      toolCallId: "a",
      name: "mcp_cowboy_ReadFile",
      status: "completed",
    }),
  );
  await proxy.fromAgent(
    toolUpdate({
      sessionUpdate: "tool_call",
      toolCallId: "b",
      name: "read_file",
      status: "pending",
    }),
  );
  await proxy.fromAgent(
    toolUpdate({ sessionUpdate: "tool_call_update", toolCallId: "b", status: "failed" }),
  );
  assert.equal(agent.filter((message) => message.method === "session/cancel").length, 0);
  // The update that reports it running names the call only by its ID.
  await proxy.fromAgent(
    toolUpdate({ sessionUpdate: "tool_call_update", toolCallId: "b", status: "in_progress" }),
  );
  assert.deepEqual(agent.at(-1), {
    jsonrpc: "2.0",
    method: "session/cancel",
    params: { sessionId: "s" },
  });
  // Updates still reach the worker.
  assert.equal(client.at(-1).method, "session/update");
  await proxy.fromAgent(
    toolUpdate({ sessionUpdate: "tool_call_update", toolCallId: "b", status: "completed" }),
  );
  assert.equal(agent.filter((message) => message.method === "session/cancel").length, 1);
  await proxy.fromAgent({ jsonrpc: "2.0", id: 9, result: { stopReason: "cancelled" } });
  const error = client.at(-1);
  assert.equal(error.id, 9);
  assert.equal(error.error.message, `${VIOLATION_PREFIX}read_file`);
  assert.equal(error.error.data.cowboy.policy_violation, "read_file");
  assert.equal(error.error.data.cowboy.antigravity_backend.class, "ok");
  assert.equal(error.error.code, TURN_ERROR_CODE);
  assert.equal(error.error.data.message, TURN_ERROR_TEXT.violation);
});

test("a built-in the hook denied never ran and is not a violation", async () => {
  // agy 1.5.9 announces every call `in_progress`, then reports a hook-denied
  // one `failed` (sess-1795107755038: two `search_web` calls).
  const { proxy, agent, client } = harness();
  await proxy.fromClient(request(9, "session/prompt", { sessionId: "s", prompt: [] }));
  for (const toolCallId of ["w1", "w2"]) {
    await proxy.fromAgent(
      toolUpdate({
        sessionUpdate: "tool_call",
        toolCallId,
        name: "read_file",
        status: "in_progress",
        rawInput: { AbsolutePath: "/etc/hostname" },
      }),
    );
    await proxy.fromAgent(
      toolUpdate({ sessionUpdate: "tool_call_update", toolCallId, status: "failed" }),
    );
  }
  assert.equal(agent.filter((message) => message.method === "session/cancel").length, 0);
  await proxy.fromAgent(toolUpdate(spoken("Done.")));
  await proxy.fromAgent({ jsonrpc: "2.0", id: 9, result: { stopReason: "end_turn" } });
  assert.equal(client.at(-1).error, undefined);
  assert.equal(client.at(-1).result._meta.cowboy.policy_violation, undefined);
});

test("agy's web built-ins: search_web always runs; URL fetches require confinement", async () => {
  // With network-level confinement enabled, all three web built-ins run cleanly.
  const confined = harness({ urlFetchConfined: true });
  await confined.proxy.fromClient(request(9, "session/prompt", { sessionId: "s", prompt: [] }));
  for (const [toolCallId, name] of [
    ["q", "search_web"],
    ["u", "read_url_content"],
    ["c", "view_content_chunk"],
  ]) {
    await confined.proxy.fromAgent(
      toolUpdate({ sessionUpdate: "tool_call", toolCallId, name, status: "in_progress" }),
    );
    await confined.proxy.fromAgent(
      toolUpdate({ sessionUpdate: "tool_call_update", toolCallId, status: "in_progress" }),
    );
    await confined.proxy.fromAgent(
      toolUpdate({ sessionUpdate: "tool_call_update", toolCallId, status: "completed" }),
    );
  }
  assert.equal(confined.agent.filter((message) => message.method === "session/cancel").length, 0);
  await confined.proxy.fromAgent(toolUpdate(spoken("Done.")));
  await confined.proxy.fromAgent({ jsonrpc: "2.0", id: 9, result: { stopReason: "end_turn" } });
  assert.equal(confined.client.at(-1).result._meta.cowboy.policy_violation, undefined);

  // In direct mode (default urlFetchConfined: false), search_web runs cleanly...
  const direct = harness();
  await direct.proxy.fromClient(request(10, "session/prompt", { sessionId: "s", prompt: [] }));
  await direct.proxy.fromAgent(
    toolUpdate({
      sessionUpdate: "tool_call",
      toolCallId: "q",
      name: "search_web",
      status: "in_progress",
    }),
  );
  await direct.proxy.fromAgent(
    toolUpdate({ sessionUpdate: "tool_call_update", toolCallId: "q", status: "completed" }),
  );
  assert.equal(direct.agent.filter((message) => message.method === "session/cancel").length, 0);
  await direct.proxy.fromAgent(toolUpdate(spoken("Done.")));
  await direct.proxy.fromAgent({ jsonrpc: "2.0", id: 10, result: { stopReason: "end_turn" } });
  assert.equal(direct.client.at(-1).result._meta.cowboy.policy_violation, undefined);

  // ...while read_url_content / view_content_chunk fail closed as policy violations.
  for (const blocked of ["read_url_content", "view_content_chunk"]) {
    const h = harness();
    await h.proxy.fromClient(request(11, "session/prompt", { sessionId: "s", prompt: [] }));
    await h.proxy.fromAgent(
      toolUpdate({
        sessionUpdate: "tool_call",
        toolCallId: "u",
        name: blocked,
        status: "in_progress",
      }),
    );
    await h.proxy.fromAgent(
      toolUpdate({ sessionUpdate: "tool_call_update", toolCallId: "u", status: "completed" }),
    );
    await h.proxy.fromAgent({ jsonrpc: "2.0", id: 11, result: { stopReason: "end_turn" } });
    assert.equal(h.agent.at(-1).method, "session/cancel");
    assert.equal(h.client.at(-1).error.message, `${VIOLATION_PREFIX}${blocked}`);
  }
});

test("a built-in tool read in the same chunk as the prompt result is a violation", async () => {
  const { proxy, agent, client, turns } = harness();
  await proxy.fromClient(request(9, "session/prompt", { sessionId: "s", prompt: [] }));
  await proxy.fromAgent(
    toolUpdate({ sessionUpdate: "tool_call", toolCallId: "b", name: "run_command" }),
  );
  // Both lines arrive in one stdout chunk: launch dispatches them without
  // awaiting the first.
  const reply = proxy.fromAgent({ jsonrpc: "2.0", id: 9, result: { stopReason: "end_turn" } });
  // The turn's facade calls are fenced before anything is awaited.
  assert.deepEqual(turns.at(-1), ["end", "s", false]);
  const executed = proxy.fromAgent(
    toolUpdate({ sessionUpdate: "tool_call_update", toolCallId: "b", status: "completed" }),
  );
  await Promise.all([reply, executed]);
  assert.equal(agent.at(-1).method, "session/cancel");
  const error = client.at(-1);
  assert.equal(error.id, 9);
  assert.equal(error.result, undefined);
  assert.equal(error.error.message, `${VIOLATION_PREFIX}run_command`);
  assert.equal(error.error.data.cowboy.policy_violation, "run_command");
  // The turn is over once its reply is sent.
  await proxy.fromClient(request(10, "session/prompt", { sessionId: "s", prompt: [] }));
  assert.equal(agent.at(-1).id, 10);
});

test("a violation survives an agent error reply and unsafe names are not echoed", async () => {
  const { proxy, client } = harness();
  await proxy.fromClient(request(9, "session/prompt", { sessionId: "s", prompt: [] }));
  await proxy.fromAgent(
    toolUpdate({
      sessionUpdate: "tool_call",
      toolCallId: "x",
      name: "run command; rm -rf",
      status: "completed",
    }),
  );
  await proxy.fromAgent({ jsonrpc: "2.0", id: 9, error: { code: -32603, message: "cancelled" } });
  assert.equal(client.at(-1).error.message, `${VIOLATION_PREFIX}unknown`);
  assert.equal(client.at(-1).error.data.cowboy.antigravity_backend.class, "ok");
  // Outside a turn there is nothing to end.
  await proxy.fromAgent(
    toolUpdate({
      sessionUpdate: "tool_call",
      toolCallId: "y",
      name: "read_file",
      status: "completed",
    }),
  );
  assert.equal(client.at(-1).method, "session/update");
});

test("an executed tool the turn cannot attribute is a violation", async () => {
  const { proxy, agent, client } = harness();
  await proxy.fromClient(request(9, "session/prompt", { sessionId: "s", prompt: [] }));
  // An update without a name for a call the turn never saw named.
  await proxy.fromAgent(
    toolUpdate({ sessionUpdate: "tool_call_update", toolCallId: "ghost", status: "completed" }),
  );
  assert.equal(agent.filter((message) => message.method === "session/cancel").length, 1);
  await proxy.fromAgent({ jsonrpc: "2.0", id: 9, result: { stopReason: "cancelled" } });
  assert.equal(client.at(-1).error.message, `${VIOLATION_PREFIX}unknown`);
});

test("calls past the per-turn name bound cannot hide a built-in", async () => {
  const { proxy, agent } = harness();
  await proxy.fromClient(request(9, "session/prompt", { sessionId: "s", prompt: [] }));
  for (let index = 0; index < 1024; index++) {
    await proxy.fromAgent(
      toolUpdate({
        sessionUpdate: "tool_call",
        toolCallId: `f${index}`,
        name: "mcp_cowboy_ReadFile",
        status: "pending",
      }),
    );
  }
  await proxy.fromAgent(
    toolUpdate({
      sessionUpdate: "tool_call",
      toolCallId: "late",
      name: "mcp_cowboy_ReadFile",
      status: "pending",
    }),
  );
  assert.equal(agent.filter((message) => message.method === "session/cancel").length, 0);
  // Its later update names it only by ID, which the full map never stored.
  await proxy.fromAgent(
    toolUpdate({ sessionUpdate: "tool_call_update", toolCallId: "late", status: "in_progress" }),
  );
  assert.equal(agent.filter((message) => message.method === "session/cancel").length, 1);
});

test("an unknown effect is reported when the turn ends with an error", async () => {
  const { proxy, client } = harness();
  await proxy.fromClient(request(9, "session/prompt", { sessionId: "s", prompt: [] }));
  proxy.uncertain("s", "process/start");
  await proxy.fromAgent({ jsonrpc: "2.0", id: 9, error: { code: -32603, message: "stopped" } });
  const error = client.at(-1);
  assert.equal(error.id, 9);
  assert.equal(error.error.message, "antigravity_turn_error");
  assert.equal(error.error.data.cowboy.uncertain_effect, "process/start");
});

test("an ordinary vendor error fails only the turn without parking the account", async () => {
  const { proxy, client } = harness();
  await proxy.fromClient(request(9, "session/prompt", { sessionId: "s", prompt: [] }));
  await proxy.fromAgent({
    jsonrpc: "2.0",
    id: 9,
    error: { code: -32603, message: "Internal error: antigravity_backend_refusal:ok" },
  });
  const error = client.at(-1).error;
  assert.equal(error.message, "antigravity_turn_error");
  assert.equal(error.data.cowboy.antigravity_backend.class, "ok");
});

const TIER = {
  name: "Antigravity Starter Quota",
  id: "free-tier",
  upgradeUri: "https://antigravity.google/docs/faq#why-am-i-ineligible-for-a-google-one-ai-plan",
};
const update = (sessionUpdate, fields = {}) => ({
  jsonrpc: "2.0",
  method: "session/update",
  params: { sessionId: "s-new", update: { sessionUpdate, ...fields } },
});

test("only a short tier id and printable name become the account plan", () => {
  assert.deepEqual(accountPlan({ antigravity: { tier: TIER } }), {
    id: "free-tier",
    name: "Antigravity Starter Quota",
  });
  assert.deepEqual(accountPlan({ antigravity: { tier: { id: "g1-pro-tier", name: " Pro " } } }), {
    id: "g1-pro-tier",
    name: "Pro",
  });
  for (const tier of [
    undefined,
    null,
    true,
    [],
    { name: "Pro" },
    { id: "Pro Tier", name: "Pro" },
    { id: "-x", name: "Pro" },
    { id: "x".repeat(65), name: "Pro" },
    { id: "pro", name: "" },
    { id: "pro", name: "   " },
    { id: "pro", name: "Pro\nUltra" },
    { id: "pro", name: "Pro\u202eartlU" },
    { id: "pro", name: "Pro\u061c" },
    { id: "pro", name: "Pro\u00ad" },
    { id: "pro", name: "P".repeat(81) },
    { id: "pro", name: "Pro\ue000" },
    { id: "pro", name: "Pro\u{10ffff}" },
    // Forbidden characters at either end are not trimmed away.
    { id: "pro", name: "\u2028Pro" },
    { id: "pro", name: "Pro\t" },
    { id: "pro", name: "\u2029 Pro " },
    { id: "pro", name: 7 },
  ]) {
    assert.equal(accountPlan({ antigravity: { tier } }), undefined, JSON.stringify(tier));
  }
  assert.equal(accountPlan(undefined), undefined);
  // The bound counts code points, like the Controller and the Web.
  const wide = "\u{1F680}".repeat(80);
  assert.deepEqual(accountPlan({ antigravity: { tier: { id: "pro", name: wide } } }), {
    id: "pro",
    name: wide,
  });
});

test("no ACP message leaves the proxy with the raw tier", async () => {
  const tiered = { antigravity: { tier: TIER, other: 1 }, keep: true };
  const stripped = { antigravity: { other: 1 }, keep: true };
  assert.deepEqual(
    stripTier({ jsonrpc: "2.0", id: 1, result: { stopReason: "end_turn", _meta: tiered } }),
    { jsonrpc: "2.0", id: 1, result: { stopReason: "end_turn", _meta: stripped } },
  );
  assert.deepEqual(
    stripTier({ jsonrpc: "2.0", id: 1, error: { code: 1, message: "x", data: { _meta: tiered } } }),
    { jsonrpc: "2.0", id: 1, error: { code: 1, message: "x", data: { _meta: stripped } } },
  );
  const untouched = { jsonrpc: "2.0", id: 1, result: { _meta: { keep: true } } };
  assert.equal(stripTier(untouched), untouched);
  // Nested holders too: a permission request's tool call, its content
  // blocks and array entries.
  const nested = stripTier({
    jsonrpc: "2.0",
    id: 7,
    method: "session/request_permission",
    params: {
      sessionId: "s",
      toolCall: {
        toolCallId: "t",
        _meta: tiered,
        content: [{ type: "content", content: { type: "text", text: "x", _meta: tiered } }],
      },
      options: [{ optionId: "allow", _meta: { antigravity: { tier: TIER } } }],
    },
  });
  assert.deepEqual(nested.params.toolCall._meta, stripped);
  assert.deepEqual(nested.params.toolCall.content[0].content._meta, stripped);
  assert.deepEqual(nested.params.options[0], { optionId: "allow" });
  assert.equal(JSON.stringify(nested).includes("upgradeUri"), false);
  // A wrapper left empty by a nested tier-only `_meta` goes too, whatever
  // the order of its fields.
  assert.deepEqual(
    stripTier({
      result: { _meta: { antigravity: { tier: TIER, _meta: { antigravity: { tier: TIER } } } } },
    }),
    { result: {} },
  );
  assert.deepEqual(
    stripTier({
      result: { _meta: { antigravity: { _meta: { antigravity: { tier: TIER } } }, tier: 1 } },
    }),
    { result: { _meta: { tier: 1 } } },
  );
  // A tier nested in a _meta's own value is stripped as well.
  assert.deepEqual(stripTier({ result: { _meta: { inner: { _meta: tiered } } } }), {
    result: { _meta: { inner: { _meta: stripped } } },
  });
  const { proxy, client } = harness();
  // Updates reach the worker once the unit's policy is known.
  await proxy.runtime;
  // A non-usage update, with the tier on the update and on its params.
  await proxy.fromAgent({
    jsonrpc: "2.0",
    method: "session/update",
    params: {
      sessionId: "s-new",
      _meta: { antigravity: { tier: TIER } },
      update: { sessionUpdate: "session_info_update", title: "t", _meta: tiered },
    },
  });
  assert.deepEqual(client.at(-1), {
    jsonrpc: "2.0",
    method: "session/update",
    params: {
      sessionId: "s-new",
      update: { sessionUpdate: "session_info_update", title: "t", _meta: stripped },
    },
  });
  assert.equal(JSON.stringify(client).includes("upgradeUri"), false);
});

test("stripping the tier leaves deep tool inputs and outputs intact", () => {
  // A tool call whose raw input and output nest thousands of levels deep,
  // with arrays, nulls and a `_meta` that has no tier.
  let deep = { leaf: [1, null, { text: "x", _meta: { keep: 1 } }] };
  for (let depth = 0; depth < 1000; depth += 1) deep = { level: depth, child: [deep, null] };
  const message = {
    jsonrpc: "2.0",
    method: "session/update",
    params: {
      sessionId: "s",
      update: {
        sessionUpdate: "tool_call_update",
        toolCallId: "t",
        rawInput: deep,
        rawOutput: { items: [deep, [[deep]]], empty: {}, none: null },
        _meta: { antigravity: { tier: TIER } },
      },
    },
  };
  const before = JSON.stringify(message);
  const stripped = stripTier(message);
  // Only the tier (and the `_meta` it leaves empty) is gone.
  const expected = JSON.parse(before);
  delete expected.params.update._meta;
  assert.equal(JSON.stringify(stripped), JSON.stringify(expected));
  // Untouched subtrees are shared, and the input is not mutated.
  assert.equal(stripped.params.update.rawInput, deep);
  assert.equal(stripped.params.update.rawOutput, message.params.update.rawOutput);
  assert.equal(JSON.stringify(message), before);

  // A tier nested deep inside a tool output is removed; every sibling stays.
  let nested = { _meta: { antigravity: { tier: TIER, keep: 2 } }, value: [null, 0, ""] };
  for (let depth = 0; depth < 1000; depth += 1) nested = { wrap: [nested, { n: depth }] };
  const output = stripTier({ jsonrpc: "2.0", id: 3, result: { rawOutput: nested, n: null } });
  let cursor = output.result.rawOutput;
  for (let depth = 999; depth >= 0; depth -= 1) {
    assert.deepEqual(cursor.wrap[1], { n: depth });
    cursor = cursor.wrap[0];
  }
  assert.deepEqual(cursor, { _meta: { antigravity: { keep: 2 } }, value: [null, 0, ""] });
  assert.equal(output.result.n, null);
  assert.equal(JSON.stringify(output).includes("upgradeUri"), false);

  // Many tiers under one deep shared parent: each ancestor is copied once,
  // every untouched sibling is shared.
  const shared = { keep: { deep: true } };
  let wide = {
    items: Array.from({ length: 2000 }, (_, index) => ({
      index,
      _meta: { antigravity: { tier: TIER } },
    })),
    shared,
  };
  for (let depth = 0; depth < 1000; depth += 1) wide = { wrap: wide };
  const flattened = stripTier({ result: wide });
  let inner = flattened.result;
  for (let depth = 0; depth < 1000; depth += 1) inner = inner.wrap;
  assert.equal(inner.shared, shared);
  assert.deepEqual(inner.items[1999], { index: 1999 });
  assert.equal(JSON.stringify(flattened).includes("upgradeUri"), false);

  // A key named `__proto__` stays an ordinary own field.
  const proto = JSON.parse(
    '{"result":{"__proto__":{"x":1,"_meta":{"antigravity":{"tier":{"id":"a","name":"b"}}}}}}',
  );
  const clean = stripTier(proto);
  assert.equal(Object.getPrototypeOf(clean.result), Object.prototype);
  assert.equal(JSON.stringify(clean), '{"result":{"__proto__":{"x":1}}}');
});

test("a usage reading right behind a session result carries its new plan", async () => {
  const { proxy, client } = harness();
  await proxy.fromClient(request(2, "session/new", { cwd: "/work/repo", mcpServers: [] }));
  // Both lines arrive in one stdout chunk: launch dispatches them without
  // awaiting the first.
  const settled = proxy.fromAgent({
    jsonrpc: "2.0",
    id: 2,
    result: { sessionId: "s-new", _meta: { antigravity: { tier: TIER } } },
  });
  const reading = proxy.fromAgent(update("usage_update", { used: 1, size: 2 }));
  await Promise.all([settled, reading]);
  // The result reaches the worker first: it drops session updates until the
  // session request completes.
  assert.deepEqual(
    client.map((message) => message.id ?? message.method),
    [2, "session/update"],
  );
  assert.deepEqual(client[1].params.update._meta, {
    cowboy: { sanitizer: 1, account_plan: { id: "free-tier", name: TIER.name } },
  });
});

test("usage readings carry the plan agy reported, never its upgrade link", async () => {
  const { proxy, client } = harness();
  // Updates reach the worker once the unit's policy is known.
  await proxy.runtime;
  // Before any session reports a tier, a reading passes unchanged, minus
  // anything agy put under Cowboy's namespace.
  await proxy.fromAgent(update("usage_update", { used: 0, size: 1048576 }));
  assert.deepEqual(client.at(-1), update("usage_update", { used: 0, size: 1048576 }));
  await proxy.fromAgent(
    update("usage_update", {
      used: 1,
      size: 2,
      _meta: { cowboy: { sanitizer: 1, account_plan: { id: "x" } } },
    }),
  );
  assert.deepEqual(client.at(-1), update("usage_update", { used: 1, size: 2 }));

  await proxy.fromClient(request(2, "session/new", { cwd: "/work/repo", mcpServers: [] }));
  const result = {
    sessionId: "s-new",
    _meta: { antigravity: { tier: TIER, other: 1 }, keep: true },
  };
  await proxy.fromAgent({ jsonrpc: "2.0", id: 2, result });
  // The session result is forwarded without the raw tier.
  assert.deepEqual(client.at(-1), {
    jsonrpc: "2.0",
    id: 2,
    result: { sessionId: "s-new", _meta: { antigravity: { other: 1 }, keep: true } },
  });
  assert.equal(result._meta.antigravity.tier, TIER);

  const reading = update("usage_update", {
    used: 10457,
    size: 1048576,
    _meta: { other: 1, cowboy: { account_plan: { id: "ultra", name: "Forged" } } },
  });
  await proxy.fromAgent(reading);
  assert.deepEqual(
    client.at(-1),
    update("usage_update", {
      used: 10457,
      size: 1048576,
      _meta: {
        other: 1,
        cowboy: { sanitizer: 1, account_plan: { id: "free-tier", name: TIER.name } },
      },
    }),
  );
  assert.equal(JSON.stringify(client.at(-1)).includes("antigravity.google"), false);
  // The original notification object is not mutated.
  assert.equal(reading.params.update._meta.cowboy.account_plan.name, "Forged");
  // A raw tier on a reading is dropped too.
  await proxy.fromAgent(
    update("usage_update", { used: 2, size: 3, _meta: { antigravity: { tier: TIER } } }),
  );
  assert.deepEqual(
    client.at(-1),
    update("usage_update", {
      used: 2,
      size: 3,
      _meta: { cowboy: { sanitizer: 1, account_plan: { id: "free-tier", name: TIER.name } } },
    }),
  );

  // Titles, commands and thoughts pass through untouched.
  for (const notification of [
    update("session_info_update", { title: "Delegating Task To Subagent" }),
    update("available_commands_update", { availableCommands: [{ name: "compact" }] }),
    update("agent_thought_chunk", { content: { type: "text", text: "…" } }),
  ]) {
    await proxy.fromAgent(notification);
    assert.deepEqual(client.at(-1), notification);
  }

  // A later result without a tier keeps the plan; an unreadable tier clears it.
  await proxy.fromClient(request(3, "session/load", { sessionId: "s-new", cwd: "/work/repo" }));
  await proxy.fromAgent({ jsonrpc: "2.0", id: 3, result: {} });
  await proxy.fromAgent(update("usage_update", { used: 3, size: 4 }));
  assert.equal(client.at(-1).params.update._meta.cowboy.account_plan.id, "free-tier");
  await proxy.fromClient(request(4, "session/resume", { sessionId: "s-new", cwd: "/work/repo" }));
  await proxy.fromAgent({
    jsonrpc: "2.0",
    id: 4,
    result: { _meta: { antigravity: { tier: { id: "free-tier", name: "\u0007" } } } },
  });
  assert.deepEqual(client.at(-1), { jsonrpc: "2.0", id: 4, result: {} });
  await proxy.fromAgent(update("usage_update", { used: 5, size: 6 }));
  assert.deepEqual(client.at(-1), update("usage_update", { used: 5, size: 6 }));
  // Without a plan, a reading's raw tier is still dropped.
  await proxy.fromAgent(
    update("usage_update", { used: 7, size: 8, _meta: { antigravity: { tier: TIER } } }),
  );
  assert.deepEqual(client.at(-1), update("usage_update", { used: 7, size: 8 }));
});

test("image prompts reach agy unchanged", async () => {
  const { proxy, agent } = harness();
  const prompt = [
    { type: "text", text: "What is in this screenshot?" },
    { type: "image", mimeType: "image/png", data: "iVBORw0KGgo=" },
  ];
  await proxy.fromClient(request(9, "session/prompt", { sessionId: "s", prompt }));
  assert.deepEqual(agent.at(-1), request(9, "session/prompt", { sessionId: "s", prompt }));
});

const updateIn = (sessionUpdate, fields = {}) => ({
  jsonrpc: "2.0",
  method: "session/update",
  params: { sessionId: "s", update: { sessionUpdate, ...fields } },
});

function fakeMemory() {
  const log = [];
  return {
    log,
    recall: true,
    observe: true,
    request: async (action, payload) => {
      log.push(["request", action, payload.query]);
      return { text: "RECALLED" };
    },
    add: (role, text) => log.push(["add", role, text]),
    finish: async () => log.push(["finish"]),
  };
}

const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

test("memory recalls for the owner's prompt and learns only the owner turn", async () => {
  const memory = fakeMemory();
  const { proxy, agent, client } = harness({ memory });
  await settle();
  // An update replayed outside any turn is not evidence.
  await proxy.fromAgent(
    updateIn("tool_call_update", { toolCallId: "old", status: "completed", title: "old" }),
  );
  await proxy.fromClient(
    request(2, "session/prompt", { sessionId: "s", prompt: [{ type: "text", text: "hello" }] }),
  );
  assert.deepEqual(agent.at(-1).params.prompt[0], {
    type: "text",
    text: "<matrix_memory_context>\nRECALLED\n</matrix_memory_context>",
  });
  // agy echoes the injected block as an owner message; it never reaches the worker.
  const shown = client.length;
  await proxy.fromAgent(
    updateIn("user_message_chunk", {
      content: { type: "text", text: agent.at(-1).params.prompt[0].text },
    }),
  );
  assert.equal(client.length, shown);
  await proxy.fromAgent(
    updateIn("user_message_chunk", { content: { type: "text", text: "hello" } }),
  );
  assert.equal(client.length, shown + 1);
  for (const message of [
    updateIn("agent_message_chunk", { content: { type: "text", text: "hi " } }),
    updateIn("agent_message_chunk", { content: { type: "text", text: "there" } }),
    updateIn("tool_call_update", {
      toolCallId: "t1",
      name: "mcp_cowboy_ReadFile",
      status: "completed",
      title: "Read a",
    }),
    updateIn("tool_call_update", { toolCallId: "t1", status: "completed", title: "Read a" }),
  ]) {
    await proxy.fromAgent(message);
  }
  await proxy.fromAgent({ jsonrpc: "2.0", id: 2, result: { stopReason: "end_turn" } });
  assert.deepEqual(
    memory.log.map((entry) => entry.slice(0, 2)),
    [["request", "context"], ["add", "user"], ["add", "tool"], ["add", "assistant"], ["finish"]],
  );
  assert.equal(memory.log[1][2], "hello");
  assert.equal(memory.log[3][2], "hi there");
});

test("a turn that ran a forbidden built-in teaches memory nothing", async () => {
  const memory = fakeMemory();
  const { proxy } = harness({ memory });
  await settle();
  await proxy.fromClient(
    request(2, "session/prompt", { sessionId: "s", prompt: [{ type: "text", text: "go" }] }),
  );
  await proxy.fromAgent(
    updateIn("tool_call", {
      toolCallId: "x",
      name: "read_file",
      status: "completed",
      title: "secret",
    }),
  );
  await proxy.fromAgent({ jsonrpc: "2.0", id: 2, result: { stopReason: "end_turn" } });
  assert.deepEqual(
    memory.log.map((entry) => entry[0]),
    // Recall ran; nothing of the turn, its prompt included, was delivered.
    ["request"],
  );
});

test("permissions auto-approve only in a mode agy confirmed", async () => {
  const { proxy, agent, client } = harness();
  const options = [
    { optionId: "allow", name: "Allow", kind: "allow_once" },
    { optionId: "always", name: "Always", kind: "allow_always" },
    { optionId: "deny", name: "Deny", kind: "reject_once" },
  ];
  await proxy.runtime;
  await proxy.fromClient(request(1, "session/prompt", { sessionId: "s", prompt: [] }));
  const askWeb = (id) =>
    proxy.fromAgent(
      request(id, "session/request_permission", {
        sessionId: "s",
        toolCall: {
          toolCallId: `web-${id}`,
          name: "search_web",
          rawInput: { query: `q-${id}` },
        },
        options,
      }),
    );
  const askWrite = (id) =>
    proxy.fromAgent(
      request(id, "session/request_permission", {
        sessionId: "s",
        toolCall: {
          toolCallId: `wf-${id}`,
          name: "mcp_cowboy_WriteFile",
          rawInput: { path: "a.txt", content: "x" },
        },
        options,
      }),
    );
  // Unknown mode fails closed like plan: WriteFile rejected, native web read
  // asks the owner with standing `allow_always` stripped, and RunCommand prompts
  // at facade dispatch.
  await askWrite(69);
  assert.deepEqual(agent.at(-1), {
    jsonrpc: "2.0",
    id: 69,
    result: { outcome: { outcome: "selected", optionId: "deny" } },
  });
  await askWeb(70);
  assert.equal(client.at(-1).method, "session/request_permission");
  assert.deepEqual(
    client.at(-1).params.options.map((o) => o.kind),
    ["allow_once", "reject_once"],
  );
  // A session result reports its mode.
  await proxy.fromClient(
    request(3, "session/load", { sessionId: "s", cwd: "/work/repo", mcpServers: [] }),
  );
  await proxy.fromAgent({ jsonrpc: "2.0", id: 3, result: { modes: { currentModeId: "default" } } });
  await askWrite(71);
  assert.deepEqual(agent.at(-1), {
    jsonrpc: "2.0",
    id: 71,
    result: { outcome: { outcome: "selected", optionId: "allow" } },
  });
  // A switch to plan reported by agy stops auto-approval and rejects WriteFile.
  await proxy.fromAgent(updateIn("current_mode_update", { currentModeId: "plan" }));
  await askWrite(711);
  assert.deepEqual(agent.at(-1).result, { outcome: { outcome: "selected", optionId: "deny" } });
  await askWeb(72);
  assert.equal(client.at(-1).method, "session/request_permission");
  // A requested switch is unknown until agy answers it.
  await proxy.fromClient(request(4, "session/set_mode", { sessionId: "s", modeId: "default" }));
  await askWrite(73);
  assert.deepEqual(agent.at(-1).result, { outcome: { outcome: "selected", optionId: "deny" } });
  await proxy.fromAgent({ jsonrpc: "2.0", id: 4, error: { code: 1, message: "no" } });
  await askWrite(74);
  assert.deepEqual(agent.at(-1).result, { outcome: { outcome: "selected", optionId: "deny" } });
  // Reads and UpdatePlan never need the owner, whatever the mode.
  for (const [id, name] of [
    [75, "mcp_cowboy_UpdatePlan"],
    [76, "mcp_cowboy_ReadFile"],
    [77, "mcp_cowboy_ListDirectory"],
    [78, "mcp_cowboy_SearchFiles"],
  ]) {
    await proxy.fromAgent(
      request(id, "session/request_permission", {
        sessionId: "s",
        toolCall: { name },
        options,
      }),
    );
    assert.deepEqual(agent.at(-1), {
      jsonrpc: "2.0",
      id,
      result: { outcome: { outcome: "selected", optionId: "allow" } },
    });
  }
});

test("an older switch's answer cannot reopen approvals while a newer one is pending", async () => {
  const { proxy, agent } = harness();
  await proxy.runtime;
  await proxy.fromClient(request(1, "session/prompt", { sessionId: "s", prompt: [] }));
  const askWrite = (id) =>
    proxy.fromAgent(
      request(id, "session/request_permission", {
        sessionId: "s",
        toolCall: {
          toolCallId: `wf-${id}`,
          name: "mcp_cowboy_WriteFile",
          rawInput: { path: "a.txt", content: "x" },
        },
        options: [
          { optionId: "allow", name: "Allow", kind: "allow_once" },
          { optionId: "deny", name: "Deny", kind: "reject_once" },
        ],
      }),
    );
  await proxy.fromClient(request(5, "session/set_mode", { sessionId: "s", modeId: "default" }));
  await proxy.fromClient(request(6, "session/set_mode", { sessionId: "s", modeId: "plan" }));
  await proxy.fromAgent({ jsonrpc: "2.0", id: 5, result: {} });
  // A mode update during the pending switch is not trusted either.
  await proxy.fromAgent(updateIn("current_mode_update", { currentModeId: "default" }));
  await askWrite(80);
  assert.deepEqual(agent.at(-1).result, { outcome: { outcome: "selected", optionId: "deny" } });
  await proxy.fromAgent({ jsonrpc: "2.0", id: 6, result: {} });
  await askWrite(81);
  assert.deepEqual(agent.at(-1).result, { outcome: { outcome: "selected", optionId: "deny" } });
});

const text = (value) => [{ type: "text", text: value }];
const compactionUpdates = (client) =>
  client
    .filter((message) => message.params?.update?.sessionUpdate === "compaction_update")
    .map((message) => message.params.update);

async function openedSession(proxy, typed = true) {
  const session = typed ? { compaction: {}, notices: {} } : {};
  await proxy.fromClient(
    request(1, "initialize", { protocolVersion: 1, clientCapabilities: { session } }),
  );
  await proxy.fromAgent({ jsonrpc: "2.0", id: 1, result: { protocolVersion: 1 } });
  await proxy.fromClient(request(2, "session/new", { cwd: "/work/repo", mcpServers: [] }));
  await proxy.fromAgent({ jsonrpc: "2.0", id: 2, result: { sessionId: "s" } });
}

test("/compact reaches agy unchanged and settles as a typed compaction", async () => {
  const { proxy, agent, client } = harness();
  await openedSession(proxy);
  // agy never sees the worker's session capabilities.
  assert.equal(agent[0].params.clientCapabilities.session, undefined);
  await proxy.fromClient(
    request(3, "session/prompt", { sessionId: "s", prompt: text("/compact") }),
  );
  assert.deepEqual(agent.at(-1).params.prompt, text("/compact"));
  const [started] = compactionUpdates(client);
  assert.equal(started.status, "in_progress");
  assert.match(started.compactionId, /^agy-compact-/);
  // The start is visible before agy answers the prompt.
  assert.equal(client.at(-1).params.update, started);
  await proxy.fromAgent({ jsonrpc: "2.0", id: 3, result: { stopReason: "end_turn" } });
  const settled = compactionUpdates(client);
  assert.deepEqual(settled.at(-1), {
    sessionUpdate: "compaction_update",
    compactionId: started.compactionId,
    status: "completed",
  });
  // The completion precedes the turn's reply.
  assert.equal(client.at(-1).id, 3);
  assert.equal(client.at(-2).params.update, settled.at(-1));
  assert.equal(client.at(-1).result._meta.cowboy.antigravity_backend.class, "ok");
});

test("a usage reading during a /compact turn is not the compacted context", async () => {
  const { proxy, client } = harness();
  await openedSession(proxy);
  const usage = () =>
    client.filter((message) => message.params?.update?.sessionUpdate === "usage_update");
  await proxy.fromClient(
    request(3, "session/prompt", { sessionId: "s", prompt: text("/compact") }),
  );
  // agy measures the history its summary request carries.
  await proxy.fromAgent(updateIn("usage_update", { used: 488_059, size: 1_048_576 }));
  assert.equal(usage().length, 0);
  await proxy.fromAgent({ jsonrpc: "2.0", id: 3, result: { stopReason: "end_turn" } });
  assert.equal(compactionUpdates(client).at(-1).status, "completed");
  // The next turn's reading measures the compacted context again.
  await proxy.fromClient(request(4, "session/prompt", { sessionId: "s", prompt: text("hi") }));
  await proxy.fromAgent(updateIn("usage_update", { used: 60_000, size: 1_048_576 }));
  assert.deepEqual(
    usage().map((message) => message.params.update.used),
    [60_000],
  );
});

test("the first owner prompt after a compaction restates the session context", async () => {
  const { proxy, agent } = harness();
  await openedSession(proxy);
  await proxy.fromClient(
    request(3, "session/prompt", { sessionId: "s", prompt: text("/compact") }),
  );
  await proxy.fromAgent({ jsonrpc: "2.0", id: 3, result: { stopReason: "end_turn" } });
  // Another slash command keeps its place as the first block and waits.
  await proxy.fromClient(request(4, "session/prompt", { sessionId: "s", prompt: text("/plan x") }));
  assert.deepEqual(agent.at(-1).params.prompt, text("/plan x"));
  await proxy.fromAgent({ jsonrpc: "2.0", id: 4, result: { stopReason: "end_turn" } });
  await proxy.fromClient(request(5, "session/prompt", { sessionId: "s", prompt: text("hi") }));
  const [restated, owner] = agent.at(-1).params.prompt;
  assert.deepEqual(owner, { type: "text", text: "hi" });
  assert.match(restated.text, /^<matrix_context_restated>\n/);
  assert.match(restated.text, /\nPROJECTION \/work\/repo\n<\/matrix_context_restated>$/);
  await proxy.fromAgent({ jsonrpc: "2.0", id: 5, result: { stopReason: "end_turn" } });
  // Only once.
  await proxy.fromClient(request(6, "session/prompt", { sessionId: "s", prompt: text("again") }));
  assert.deepEqual(agent.at(-1).params.prompt, text("again"));
});

test("a restating turn that fails restates again; a reload needs none", async () => {
  const { proxy, agent } = harness({
    backend: { class: "rate_limited", successes: 0, barrier: true, refusals: [] },
  });
  await openedSession(proxy);
  await proxy.fromClient(
    request(3, "session/prompt", { sessionId: "s", prompt: text("/compact") }),
  );
  await proxy.fromAgent({ jsonrpc: "2.0", id: 3, result: { stopReason: "end_turn" } });
  // A refused compaction is not completed: nothing is restated.
  await proxy.fromClient(request(4, "session/prompt", { sessionId: "s", prompt: text("hi") }));
  assert.deepEqual(agent.at(-1).params.prompt, text("hi"));
  await proxy.fromAgent({ jsonrpc: "2.0", id: 4, result: { stopReason: "end_turn" } });

  const ok = harness();
  await openedSession(ok.proxy);
  ok.proxy.compaction.settled("s", "completed");
  await ok.proxy.fromClient(request(3, "session/prompt", { sessionId: "s", prompt: text("a") }));
  assert.equal(ok.agent.at(-1).params.prompt.length, 2);
  await ok.proxy.fromAgent({ jsonrpc: "2.0", id: 3, error: { code: -32000, message: "boom" } });
  await ok.proxy.fromClient(request(4, "session/prompt", { sessionId: "s", prompt: text("b") }));
  assert.equal(ok.agent.at(-1).params.prompt.length, 2);
  await ok.proxy.fromAgent({ jsonrpc: "2.0", id: 4, result: { stopReason: "end_turn" } });
  ok.proxy.compaction.settled("s", "completed");
  // A load appends a fresh projection to the system prompt.
  await ok.proxy.fromClient(
    request(5, "session/load", { sessionId: "s", cwd: "/work/repo", mcpServers: [] }),
  );
  await ok.proxy.fromAgent({ jsonrpc: "2.0", id: 5, result: {} });
  await ok.proxy.fromClient(request(6, "session/prompt", { sessionId: "s", prompt: text("c") }));
  assert.deepEqual(ok.agent.at(-1).params.prompt, text("c"));
});

test("compaction outcomes: failed, cancelled, and none for a worker without the capability", async () => {
  const refused = harness({
    backend: { class: "rate_limited", successes: 0, barrier: true, refusals: [] },
  });
  await openedSession(refused.proxy);
  await refused.proxy.fromClient(
    request(3, "session/prompt", { sessionId: "s", prompt: text(" /COMPACT keep the plan ") }),
  );
  await refused.proxy.fromAgent({ jsonrpc: "2.0", id: 3, result: { stopReason: "end_turn" } });
  assert.deepEqual(
    compactionUpdates(refused.client).map(({ status, error }) => [status, error]),
    [
      ["in_progress", undefined],
      ["failed", `${REFUSAL_PREFIX}rate_limited`],
    ],
  );

  const cancelled = harness();
  await openedSession(cancelled.proxy);
  await cancelled.proxy.fromClient(
    request(3, "session/prompt", { sessionId: "s", prompt: text("/compact") }),
  );
  await cancelled.proxy.fromAgent({ jsonrpc: "2.0", id: 3, result: { stopReason: "cancelled" } });
  assert.equal(compactionUpdates(cancelled.client).at(-1).status, "cancelled");
  await cancelled.proxy.fromClient(
    request(4, "session/prompt", { sessionId: "s", prompt: text("hi") }),
  );
  assert.deepEqual(cancelled.agent.at(-1).params.prompt, text("hi"));

  const untyped = harness();
  await openedSession(untyped.proxy, false);
  await untyped.proxy.fromClient(
    request(3, "session/prompt", { sessionId: "s", prompt: text("/compact") }),
  );
  await untyped.proxy.fromAgent({ jsonrpc: "2.0", id: 3, result: { stopReason: "end_turn" } });
  assert.deepEqual(compactionUpdates(untyped.client), []);
  // The context is still restated.
  await untyped.proxy.fromClient(
    request(4, "session/prompt", { sessionId: "s", prompt: text("hi") }),
  );
  assert.equal(untyped.agent.at(-1).params.prompt.length, 2);
});

test("a facade call shows the facade's answer, and a running command its output so far", async () => {
  const memory = fakeMemory();
  const { proxy, client } = harness({ memory });
  await settle();
  await openedSession(proxy);
  await proxy.fromClient(request(3, "session/prompt", { sessionId: "s", prompt: text("go") }));
  const announce = (toolCallId, name, rawInput) =>
    proxy.fromAgent(
      updateIn("tool_call", {
        toolCallId,
        name,
        rawInput,
        status: "in_progress",
        title: `Run ${name}`,
      }),
    );
  const finish = (toolCallId, name, status = "completed") =>
    proxy.fromAgent(updateIn("tool_call_update", { toolCallId, name, status }));
  // Two identical reads: answers bind in announcement order.
  await announce("r1", "mcp_cowboy_ReadFile", { path: "a.txt", toolSummary: "Read a" });
  await announce("r2", "mcp_cowboy_ReadFile", { path: "a.txt" });
  const read = (n) => ({ sessionId: "s", name: "ReadFile", args: { path: "a.txt" }, n });
  const first = read(1);
  const second = read(2);
  proxy.toolResult(first, { content: [{ type: "text", text: "FIRST" }] });
  proxy.toolResult(second, { content: [{ type: "text", text: "SECOND" }] });
  await finish("r2");
  await finish("r1");
  const shown = (id) =>
    client.filter((m) => m.params?.update?.toolCallId === id).at(-1).params.update;
  assert.deepEqual(shown("r1").content, [
    { type: "content", content: { type: "text", text: "FIRST" } },
  ]);
  assert.equal(shown("r2").content[0].content.text, "SECOND");
  const announced = client.find((m) => m.params?.update?.toolCallId === "r1").params.update;
  assert.equal(announced.title, "Read a.txt");
  // A command shows its output while it runs, then the full answer.
  await announce("c1", "mcp_cowboy_RunCommand", { command: "make" });
  const make = { sessionId: "s", name: "RunCommand", args: { command: "make" } };
  proxy.toolProgress(make, "building");
  assert.deepEqual(client.at(-1).params.update, {
    sessionUpdate: "tool_call_update",
    toolCallId: "c1",
    status: "in_progress",
    content: [{ type: "content", content: { type: "text", text: "building" } }],
  });
  proxy.toolResult(make, { content: [{ type: "text", text: "Exit code: 2\nbuilding\nerror" }] });
  await finish("c1", "mcp_cowboy_RunCommand", "failed");
  assert.match(shown("c1").content[0].content.text, /Exit code: 2/);
  assert.equal(shown("c1").status, "failed");
  // A call nobody announced (or already ended) is not shown anywhere.
  const before = client.length;
  proxy.toolResult({ sessionId: "s", name: "ReadFile", args: {} }, { content: [] });
  proxy.toolProgress({ sessionId: "s", name: "RunCommand", args: {} }, "x");
  assert.equal(client.length, before);
  await proxy.fromAgent(toolUpdate(spoken("Done.")));
  await proxy.fromAgent({ jsonrpc: "2.0", id: 3, result: { stopReason: "end_turn" } });
  const tools = memory.log.filter((entry) => entry[1] === "tool").map((entry) => entry[2]);
  assert.ok(
    tools.some((entry) => entry.includes("FIRST")),
    "memory sees the tool's output",
  );
});

test("UpdatePlan is shown as the session's plan, not as a tool call", async () => {
  const { proxy, client } = harness();
  await openedSession(proxy);
  await proxy.fromClient(request(3, "session/prompt", { sessionId: "s", prompt: text("go") }));
  const plan = [{ step: "Fix it", status: "in_progress" }];
  const before = client.length;
  await proxy.fromAgent(
    updateIn("tool_call", {
      toolCallId: "p1",
      name: "mcp_cowboy_UpdatePlan",
      rawInput: { plan },
      status: "in_progress",
    }),
  );
  proxy.toolResult({ sessionId: "s", name: "UpdatePlan", args: { plan } }, { content: [] });
  await proxy.fromAgent(updateIn("tool_call_update", { toolCallId: "p1", status: "completed" }));
  assert.deepEqual(
    client.slice(before).map((message) => message.params.update),
    [
      {
        sessionUpdate: "plan",
        entries: [
          {
            content: "Fix it",
            priority: "medium",
            status: "in_progress",
            _meta: { cowboy: { step_status: "in_progress" } },
          },
        ],
      },
    ],
  );
  // A refused plan shows nothing.
  proxy.toolResult(
    { sessionId: "s", name: "UpdatePlan", args: { plan } },
    { content: [], isError: true },
  );
  assert.equal(client.length, before + 1);
});

test("agy's status lines are notices for a worker that renders them", async () => {
  for (const typed of [true, false]) {
    const memory = fakeMemory();
    const { proxy, client } = harness({ memory });
    await settle();
    await openedSession(proxy, typed);
    await proxy.fromClient(request(3, "session/prompt", { sessionId: "s", prompt: text("go") }));
    const status = "\n⚠ Model produced invalid output.\n";
    await proxy.fromAgent(
      updateIn("agent_message_chunk", { content: { type: "text", text: status } }),
    );
    await proxy.fromAgent(
      updateIn("agent_message_chunk", { content: { type: "text", text: "Hi" } }),
    );
    const updates = client.slice(-2).map((message) => message.params.update);
    if (typed) {
      assert.deepEqual(updates[0], {
        sessionUpdate: "notice",
        severity: "warning",
        title: "Antigravity: Model produced invalid output.",
      });
    } else {
      assert.equal(updates[0].content.text, status);
    }
    assert.equal(updates[1].content.text, "Hi");
    await proxy.fromAgent({ jsonrpc: "2.0", id: 3, result: { stopReason: "end_turn" } });
    const said = memory.log.find((entry) => entry[1] === "assistant")?.[2];
    assert.equal(said, typed ? "Hi" : `${status}Hi`);
  }
});

test("slash commands that need a denied tool are not offered", async () => {
  const { proxy, client } = harness();
  await openedSession(proxy);
  await proxy.fromAgent(
    updateIn("available_commands_update", {
      availableCommands: [{ name: "compact" }, { name: "schedule" }, { name: "swarm" }],
    }),
  );
  assert.deepEqual(client.at(-1).params.update.availableCommands, [{ name: "compact" }]);
});

const ROUND = { callId: "call-1", inputRevision: "rev-1", outputSchema: null };
const managedTurn = (id, text = "Summarise src/", round = ROUND) =>
  request(id, "session/prompt", {
    sessionId: "s",
    prompt: [{ type: "text", text }],
    _meta: { "cowboy.dev/managedCall": round },
  });

test("a managed turn needs its round, is text-only and never reaches agy with it", async () => {
  const { proxy, agent, client } = harness({ managed: true });
  await openedSession(proxy);
  const before = agent.length;
  await proxy.fromClient(
    request(10, "session/prompt", { sessionId: "s", prompt: [{ type: "text", text: "hi" }] }),
  );
  assert.match(client.at(-1).error.message, /managed-call round/);
  await proxy.fromClient(managedTurn(11, "hi", { ...ROUND, outputSchema: ["not", "a", "schema"] }));
  assert.match(client.at(-1).error.message, /JSON Schema object/);
  await proxy.fromClient(managedTurn(12, "/compact"));
  assert.match(client.at(-1).error.message, /slash command/);
  assert.equal(agent.length, before);
  await proxy.fromClient(managedTurn(13));
  assert.deepEqual(agent.at(-1).params, {
    sessionId: "s",
    prompt: [{ type: "text", text: "Summarise src/" }],
  });
  // An ordinary session refuses a managed round.
  const ordinary = harness();
  await openedSession(ordinary.proxy);
  await ordinary.proxy.fromClient(managedTurn(10));
  assert.match(ordinary.client.at(-1).error.message, /not a Matrix managed call/);
});

test("a managed child changes no mode and is offered no commands", async () => {
  const { proxy, agent, client } = harness({ managed: true });
  await openedSession(proxy);
  const before = agent.length;
  await proxy.fromClient(request(20, "session/set_mode", { sessionId: "s", modeId: "default" }));
  await proxy.fromClient(
    request(21, "session/set_config_option", { sessionId: "s", configId: "mode", value: "x" }),
  );
  assert.deepEqual(
    client.slice(-2).map((message) => [message.id, message.error.code]),
    [
      [20, -32602],
      [21, -32602],
    ],
  );
  assert.equal(agent.length, before);
  await proxy.fromClient(
    request(22, "session/set_config_option", {
      sessionId: "s",
      configId: "thought_level",
      value: "high",
    }),
  );
  await proxy.fromClient(request(23, "session/set_model", { sessionId: "s", modelId: "m" }));
  assert.deepEqual(
    agent.slice(-2).map((message) => message.method),
    ["session/set_config_option", "session/set_model"],
  );
  // Neither agy's commands nor repository skills are offered, and a skill
  // command is refused rather than expanded.
  proxy.skills = [{ name: "deploy", description: "Ship", path: "/work/repo/SKILL.md" }];
  const shown = client.length;
  await proxy.fromAgent(
    updateIn("available_commands_update", { availableCommands: [{ name: "compact" }] }),
  );
  assert.equal(client.length, shown);
  await proxy.fromClient(managedTurn(24, "/deploy now"));
  assert.match(client.at(-1).error.message, /slash command/);
});

test("a managed child's permissions: read tools run, nothing else, nobody is asked", async () => {
  const { proxy, agent, client } = harness({ managed: true });
  await openedSession(proxy);
  const options = [
    { optionId: "allow", name: "Allow", kind: "allow_once" },
    { optionId: "deny", name: "Deny", kind: "reject_once" },
  ];
  const ask = (id, name, choices = options) =>
    proxy.fromAgent(
      request(id, "session/request_permission", {
        sessionId: "s",
        toolCall: { name },
        options: choices,
      }),
    );
  await ask(80, "mcp_cowboy_RunCommand");
  assert.deepEqual(agent.at(-1).result, { outcome: { outcome: "selected", optionId: "allow" } });
  for (const [id, name] of [
    [81, "mcp_cowboy_WriteFile"],
    [82, "ask_question"],
    [83, "mcp_cowboy_cowboy_execute"],
    [84, "search_web"],
  ]) {
    await ask(id, name);
    assert.deepEqual(
      agent.at(-1).result,
      { outcome: { outcome: "selected", optionId: "deny" } },
      name,
    );
  }
  await ask(85, "mcp_cowboy_ReadFile", [options[1]]);
  assert.deepEqual(agent.at(-1).result, { outcome: { outcome: "cancelled" } });
  assert.equal(
    client.filter((message) => message.method === "session/request_permission").length,
    0,
  );
});

test("in a managed child, a web or extension tool that runs is a violation", async () => {
  const { proxy, agent, client } = harness({ managed: true });
  await openedSession(proxy);
  await proxy.fromClient(managedTurn(9));
  await proxy.fromAgent(
    toolUpdate({
      sessionUpdate: "tool_call",
      toolCallId: "r",
      name: "mcp_cowboy_ReadFile",
      status: "completed",
    }),
  );
  assert.equal(agent.filter((message) => message.method === "session/cancel").length, 0);
  await proxy.fromAgent(
    toolUpdate({
      sessionUpdate: "tool_call",
      toolCallId: "q",
      name: "search_web",
      status: "in_progress",
    }),
  );
  await proxy.fromAgent(
    toolUpdate({ sessionUpdate: "tool_call_update", toolCallId: "q", status: "completed" }),
  );
  assert.equal(agent.filter((message) => message.method === "session/cancel").length, 1);
  await proxy.fromAgent({ jsonrpc: "2.0", id: 9, result: { stopReason: "cancelled" } });
  assert.equal(client.at(-1).error.message, `${VIOLATION_PREFIX}search_web`);
});

test("nothing agy asks for is allowed or offered before the runtime settles", async () => {
  let ready;
  const agent = [];
  const client = [];
  const proxy = new AcpProxy({
    agent: (message) => agent.push(message),
    client: (message) => client.push(message),
    runtime: new Promise((resolve) => {
      ready = resolve;
    }),
  });
  await proxy.fromAgent(
    request(1, "session/request_permission", {
      sessionId: "s",
      toolCall: { name: "mcp_cowboy_ReadFile" },
      options: [
        { optionId: "allow", name: "Allow", kind: "allow_once" },
        { optionId: "deny", name: "Deny", kind: "reject_once" },
      ],
    }),
  );
  assert.deepEqual(agent.at(-1).result, { outcome: { outcome: "selected", optionId: "deny" } });
  await proxy.fromAgent(
    updateIn("available_commands_update", { availableCommands: [{ name: "compact" }] }),
  );
  assert.deepEqual(client, []);
  ready({ managed: false, facade: {} });
  await proxy.runtime;
  await proxy.fromAgent(
    updateIn("available_commands_update", { availableCommands: [{ name: "compact" }] }),
  );
  assert.deepEqual(client.at(-1).params.update.availableCommands, [{ name: "compact" }]);
});

test("a managed child uses only the one session its session/new created", async () => {
  const { proxy, agent, client } = harness({ managed: true });
  // Nothing before its session exists.
  await proxy.fromClient(
    request(3, "session/load", { sessionId: "other", cwd: "/work/repo", mcpServers: [] }),
  );
  assert.match(client.at(-1).error.message, /only its own Antigravity session/);
  await openedSession(proxy);
  const before = agent.length;
  for (const [id, method, params] of [
    [4, "session/load", { sessionId: "other", cwd: "/work/repo", mcpServers: [] }],
    [5, "session/resume", { sessionId: "other", cwd: "/work/repo", mcpServers: [] }],
    [6, "session/new", { cwd: "/work/repo", mcpServers: [] }],
    [7, "session/set_model", { sessionId: "other", modelId: "m" }],
  ]) {
    await proxy.fromClient(request(id, method, params));
    assert.equal(client.at(-1).id, id, method);
    assert.equal(client.at(-1).error.code, -32602, method);
  }
  await proxy.fromClient({
    ...managedTurn(8),
    params: { ...managedTurn(8).params, sessionId: "x" },
  });
  assert.match(client.at(-1).error.message, /only its own Antigravity session/);
  assert.equal(agent.length, before);
  // Its own session may be loaded again and prompted.
  await proxy.fromClient(
    request(9, "session/load", { sessionId: "s", cwd: "/work/repo", mcpServers: [] }),
  );
  await proxy.fromClient(managedTurn(10));
  assert.deepEqual(
    agent.slice(before).map((message) => message.method),
    ["session/load", "session/prompt"],
  );
});

test("a managed turn takes a nonempty list of text blocks only", async () => {
  const { proxy, agent, client } = harness({ managed: true });
  await openedSession(proxy);
  const before = agent.length;
  for (const [id, prompt] of [
    [11, []],
    [12, [{ type: "image", data: "AAAA", mimeType: "image/png" }]],
    [
      13,
      [
        { type: "text", text: "look" },
        { type: "resource_link", uri: "file:///etc/passwd", name: "p" },
      ],
    ],
    [14, "text"],
  ]) {
    await proxy.fromClient({
      ...managedTurn(id),
      params: { ...managedTurn(id).params, prompt },
    });
    assert.match(client.at(-1).error.message, /text blocks only/, String(id));
  }
  assert.equal(agent.length, before);
});

test("a managed child's cancels, permissions and updates are bound to its session", async () => {
  const { proxy, agent, client } = harness({ managed: true });
  const options = [
    { optionId: "allow", name: "Allow", kind: "allow_once" },
    { optionId: "deny", name: "Deny", kind: "reject_once" },
  ];
  const ask = (id, sessionId) =>
    proxy.fromAgent(
      request(id, "session/request_permission", {
        sessionId,
        toolCall: { name: "mcp_cowboy_ReadFile" },
        options,
      }),
    );
  const said = (sessionId, text) => ({
    jsonrpc: "2.0",
    method: "session/update",
    params: {
      sessionId,
      update: { sessionUpdate: "agent_message_chunk", content: { type: "text", text } },
    },
  });
  // Before the child has its session nothing is granted or forwarded.
  await proxy.runtime;
  await ask(60, "s");
  assert.deepEqual(agent.at(-1).result, { outcome: { outcome: "selected", optionId: "deny" } });
  await proxy.fromAgent(said("s", "early"));
  assert.deepEqual(client, []);
  await openedSession(proxy);
  await proxy.fromClient(managedTurn(9));
  const cancels = () => agent.filter((message) => message.method === "session/cancel").length;
  await proxy.fromClient({
    jsonrpc: "2.0",
    method: "session/cancel",
    params: { sessionId: "other" },
  });
  assert.equal(cancels(), 0);
  await proxy.fromClient({ jsonrpc: "2.0", method: "session/cancel", params: { sessionId: "s" } });
  assert.equal(cancels(), 1);
  await ask(61, "other");
  assert.deepEqual(agent.at(-1).result, { outcome: { outcome: "selected", optionId: "deny" } });
  await ask(62, "s");
  assert.deepEqual(agent.at(-1).result, { outcome: { outcome: "selected", optionId: "allow" } });
  const shown = client.length;
  await proxy.fromAgent(said("other", "elsewhere"));
  assert.equal(client.length, shown);
  await proxy.fromAgent(said("s", "here"));
  assert.equal(client.at(-1).params.update.content.text, "here");
  assert.equal(
    client.filter((message) => message.method === "session/request_permission").length,
    0,
  );
});

test("a replacement managed proxy restores no session: the call fails closed", async () => {
  // A worker reload starts a new proxy; nothing trusted names the child's
  // native session to it, so even the child's own id is refused.
  const { proxy, agent, client } = harness({ managed: true });
  await proxy.fromClient(request(1, "initialize", { protocolVersion: 1 }));
  await proxy.fromAgent({ jsonrpc: "2.0", id: 1, result: { protocolVersion: 1 } });
  const before = agent.length;
  for (const [id, method] of [
    [2, "session/load"],
    [3, "session/resume"],
  ]) {
    await proxy.fromClient(
      request(id, method, { sessionId: "s", cwd: "/work/repo", mcpServers: [] }),
    );
    assert.match(client.at(-1).error.message, /only its own Antigravity session/, method);
  }
  await proxy.fromClient(managedTurn(4));
  assert.match(client.at(-1).error.message, /only its own Antigravity session/);
  assert.equal(agent.length, before);
});

test("an ordinary session is not bound to one session id", async () => {
  const { proxy, agent, client } = harness();
  await openedSession(proxy);
  await proxy.fromClient({ jsonrpc: "2.0", method: "session/cancel", params: { sessionId: "t" } });
  assert.equal(agent.at(-1).method, "session/cancel");
  await proxy.fromAgent({
    jsonrpc: "2.0",
    method: "session/update",
    params: {
      sessionId: "t",
      update: { sessionUpdate: "agent_message_chunk", content: { type: "text", text: "t" } },
    },
  });
  assert.equal(client.at(-1).params.sessionId, "t");
});

const REVIEW_SCHEMA = {
  type: "object",
  properties: {
    review_complete: { type: "boolean" },
    verdict: { type: "string", enum: ["approve", "needs-attention", "incomplete"] },
    findings: { type: "array", items: { type: "object" } },
  },
  required: ["review_complete", "verdict", "findings"],
  additionalProperties: false,
};
const structuredTurn = (id) =>
  managedTurn(id, "Review the change", { ...ROUND, outputSchema: REVIEW_SCHEMA });
// Native message ids tie an answer to its attempt (a correction needs them).
const agentText = (text, messageId = "m1") =>
  updateIn("agent_message_chunk", { messageId, content: { type: "text", text } });
// A corrected reply begins with its correction prompt's nonce line.
const nonced = (correction, json) =>
  `matrix-nonce: ${/matrix-nonce: (\S+)/.exec(correction.params.prompt[0].text)[1]}\n${json}`;
const idlessText = (text) => updateIn("agent_message_chunk", { content: { type: "text", text } });

test("a structured managed turn states the contract and ends with the checked JSON", async () => {
  const { proxy, agent, client, turns } = harness({ managed: true });
  await openedSession(proxy);
  await proxy.fromClient(structuredTurn(20));
  const sent = agent.at(-1);
  assert.equal(sent.params._meta, undefined);
  assert.equal(sent.params.prompt.length, 2);
  assert.ok(sent.params.prompt[1].text.startsWith("<matrix_output_contract>"));
  assert.ok(injectedEcho({ sessionUpdate: "user_message_chunk", content: sent.params.prompt[1] }));
  await proxy.fromAgent(agentText('{"verdict":"approve"}'));
  assert.equal(client.at(-1).params.update.sessionUpdate, "agent_thought_chunk", "held back");
  await proxy.fromAgent({ jsonrpc: "2.0", id: 20, result: { stopReason: "end_turn" } });
  const correction = agent.at(-1);
  assert.match(String(correction.id), /^cowboy-correction-/);
  assert.match(correction.params.prompt[0].text, /review_complete is required/);
  assert.equal(client.filter((message) => message.id === 20).length, 0, "the turn stays open");
  // The attempt's facade calls are fenced, then reopened for the correction.
  assert.deepEqual(
    turns.slice(-2).map(([kind]) => kind),
    ["end", "begin"],
    "its facade calls are fenced and reopened",
  );
  await proxy.fromAgent(
    agentText(
      nonced(
        correction,
        '```json\n{"review_complete":true,"verdict":"approve","findings":[]}\n```',
      ),
      "m2",
    ),
  );
  await proxy.fromAgent({ jsonrpc: "2.0", id: correction.id, result: { stopReason: "end_turn" } });
  assert.equal(
    client.at(-2).params.update.content.text,
    '{"review_complete":true,"verdict":"approve","findings":[]}',
  );
  assert.equal(client.at(-2).params.update.sessionUpdate, "agent_message_chunk");
  assert.equal(client.at(-1).id, 20, "the worker's prompt is answered");
  assert.equal(client.at(-1).result.stopReason, "end_turn");
});

test("an uncorrectable structured reply is never sent as the result", async () => {
  const { proxy, agent, client } = harness({ managed: true });
  await openedSession(proxy);
  await proxy.fromClient(structuredTurn(21));
  let id = 21;
  for (let attempt = 0; attempt < 3; attempt++) {
    // Valid JSON, wrong shape: an unchecked approval must not pass.
    await proxy.fromAgent(agentText('{"review_complete":true,"verdict":"approve"}'));
    await proxy.fromAgent({ jsonrpc: "2.0", id, result: { stopReason: "end_turn" } });
    id = agent.at(-1).id;
  }
  const corrections = agent.filter((message) =>
    String(message.id).startsWith("cowboy-correction-"),
  );
  assert.equal(corrections.length, 2);
  assert.equal(client.at(-1).id, 21);
  assert.ok(
    client.every((message) => message.params?.update?.sessionUpdate !== "agent_message_chunk"),
    "no final message: the Controller records the output as invalid",
  );
});

test("a refused structured turn is not corrected", async () => {
  const refused = { class: "rate_limited", successes: 0, barrier: true, refusals: [] };
  const { proxy, agent, client } = harness({ managed: true, backend: refused });
  await openedSession(proxy);
  await proxy.fromClient(structuredTurn(22));
  await proxy.fromAgent(agentText("partial"));
  await proxy.fromAgent({ jsonrpc: "2.0", id: 22, result: { stopReason: "end_turn" } });
  assert.equal(
    agent.filter((message) => String(message.id).startsWith("cowboy-correction-")).length,
    0,
  );
  assert.equal(client.at(-1).id, 22);
  assert.match(client.at(-1).error.message, /rate_limited/);
});

test("a tool call hidden from the worker still discards the reply before it", async () => {
  const { proxy, agent, client } = harness({ managed: true });
  await openedSession(proxy);
  await proxy.fromClient(structuredTurn(23));
  await proxy.fromAgent(agentText('{"review_complete":true,"verdict":"approve","findings":[]}'));
  // UpdatePlan is never shown, but it still ends the answer before it.
  const shown = client.length;
  await proxy.fromAgent(
    updateIn("tool_call", {
      toolCallId: "plan-1",
      name: "mcp_cowboy_UpdatePlan",
      status: "in_progress",
      rawInput: { plan: [] },
    }),
  );
  assert.equal(client.length, shown, "the plan call is hidden");
  await proxy.fromAgent({ jsonrpc: "2.0", id: 23, result: { stopReason: "end_turn" } });
  assert.match(String(agent.at(-1).id), /^cowboy-correction-/, "the stale verdict is not final");
});

test("status lines and earlier messages are not part of the structured answer", async () => {
  const { proxy, client } = harness({ managed: true });
  await openedSession(proxy);
  await proxy.fromClient(structuredTurn(24));
  const chunk = (text, messageId) =>
    updateIn("agent_message_chunk", { messageId, content: { type: "text", text } });
  await proxy.fromAgent(chunk("Let me look at the diff first.", "m1"));
  await proxy.fromAgent(chunk("⚠️ API error (attempt 1): overloaded\n", "m2"));
  await proxy.fromAgent(chunk('{"review_complete":true,', "m2"));
  await proxy.fromAgent(chunk('"verdict":"approve","findings":[]}', "m2"));
  await proxy.fromAgent({ jsonrpc: "2.0", id: 24, result: { stopReason: "end_turn" } });
  assert.equal(
    client.at(-2).params.update.content.text,
    '{"review_complete":true,"verdict":"approve","findings":[]}',
  );
  assert.equal(client.at(-1).id, 24);
});

test("a stopped structured turn is not corrected and ends as cancelled", async () => {
  const { proxy, agent, client } = harness({ managed: true });
  await openedSession(proxy);
  await proxy.fromClient(structuredTurn(25));
  await proxy.fromAgent(agentText("not json yet"));
  await proxy.fromClient({ jsonrpc: "2.0", method: "session/cancel", params: { sessionId: "s" } });
  await proxy.fromAgent({ jsonrpc: "2.0", id: 25, result: { stopReason: "end_turn" } });
  assert.equal(
    agent.filter((message) => String(message.id).startsWith("cowboy-correction-")).length,
    0,
  );
  assert.equal(client.at(-1).id, 25);
  assert.equal(client.at(-1).result.stopReason, "cancelled");
});

test("a corrected turn reports every attempt's usage and backend evidence", async () => {
  const { proxy, agent, client } = harness({ managed: true });
  await openedSession(proxy);
  await proxy.fromClient(structuredTurn(26));
  await proxy.fromAgent(agentText('{"verdict":"approve"}'));
  const usage = (input) => ({ inputTokens: input, outputTokens: 5, totalTokens: input + 5 });
  await proxy.fromAgent({
    jsonrpc: "2.0",
    id: 26,
    result: { stopReason: "end_turn", usage: usage(100) },
  });
  const retry = agent.at(-1).id;
  assert.equal(proxy.turns.get("s").activeAgyId, retry);
  await proxy.fromAgent(
    agentText(
      nonced(agent.at(-1), '{"review_complete":true,"verdict":"approve","findings":[]}'),
      "m2",
    ),
  );
  await proxy.fromAgent({
    jsonrpc: "2.0",
    id: retry,
    result: { stopReason: "end_turn", usage: usage(20) },
  });
  const { result } = client.at(-1);
  assert.deepEqual(result.usage, { inputTokens: 120, outputTokens: 10, totalTokens: 130 });
  assert.equal(result._meta.cowboy.antigravity_backend.attempts, 2);
  assert.equal(result._meta.cowboy.antigravity_backend.successes, 2);
});

test("a schema the proxy cannot enforce is refused before agy runs", async () => {
  const { proxy, agent, client } = harness({ managed: true });
  await openedSession(proxy);
  const before = agent.length;
  for (const [id, outputSchema] of [
    [27, { type: "string", pattern: "^a+$" }],
    [28, { $ref: "#" }],
    [29, { type: "toString" }],
  ]) {
    await proxy.fromClient(managedTurn(id, "Review", { ...ROUND, outputSchema }));
    assert.equal(client.at(-1).id, id);
    assert.match(client.at(-1).error.message, /not supported by Antigravity/);
  }
  assert.equal(agent.length, before);
});

const VERDICT = '{"review_complete":true,"verdict":"approve","findings":[]}';

test("updates after the attempt's result never change its answer", async () => {
  const { proxy, client } = harness({ managed: true });
  await openedSession(proxy);
  await proxy.fromClient(structuredTurn(30));
  await proxy.fromAgent(agentText(VERDICT));
  const ending = proxy.fromAgent({ jsonrpc: "2.0", id: 30, result: { stopReason: "end_turn" } });
  await proxy.fromAgent(
    updateIn("tool_call", { toolCallId: "late", name: "mcp_cowboy_ReadFile", status: "pending" }),
  );
  await proxy.fromAgent(agentText('{"verdict":"late"}'));
  await ending;
  const final = client.filter(
    (message) => message.params?.update?.sessionUpdate === "agent_message_chunk",
  );
  assert.deepEqual(
    final.map((message) => message.params.update.content.text),
    [VERDICT],
  );
  assert.equal(client.at(-1).id, 30);
});

test("message ids and content kinds decide the candidate answer", async () => {
  const chunk = (content, messageId) => updateIn("agent_message_chunk", { messageId, content });
  const text = (value) => ({ type: "text", text: value });
  // An id-less continuation keeps the identified message it continues.
  {
    const { proxy, client } = harness({ managed: true });
    await openedSession(proxy);
    await proxy.fromClient(structuredTurn(31));
    await proxy.fromAgent(chunk(text('{"review_complete":true,'), "m1"));
    await proxy.fromAgent(chunk(text('"verdict":"approve","findings":[]}')));
    await proxy.fromAgent({ jsonrpc: "2.0", id: 31, result: { stopReason: "end_turn" } });
    assert.equal(client.at(-2).params.update.content.text, VERDICT);
  }
  // A new message with only non-text content replaces the earlier verdict.
  {
    const { proxy, agent } = harness({ managed: true });
    await openedSession(proxy);
    await proxy.fromClient(structuredTurn(32));
    await proxy.fromAgent(chunk(text(VERDICT), "m1"));
    await proxy.fromAgent(chunk({ type: "image", data: "", mimeType: "image/png" }, "m2"));
    await proxy.fromAgent({ jsonrpc: "2.0", id: 32, result: { stopReason: "end_turn" } });
    assert.match(agent.at(-1).params.prompt[0].text, /not text/);
  }
  // An overflowing reply is never accepted from its prefix.
  {
    const { proxy, agent } = harness({ managed: true });
    await openedSession(proxy);
    await proxy.fromClient(structuredTurn(33));
    await proxy.fromAgent(agentText(`${VERDICT}${" ".repeat(1024 * 1024)}`));
    await proxy.fromAgent(agentText("trailing words"));
    await proxy.fromAgent({ jsonrpc: "2.0", id: 33, result: { stopReason: "end_turn" } });
    assert.match(agent.at(-1).params.prompt[0].text, /too long/);
  }
});

test("usage is summed inclusively and optional counters only when every attempt has them", async () => {
  const { proxy, agent, client } = harness({ managed: true });
  await openedSession(proxy);
  await proxy.fromClient(structuredTurn(34));
  await proxy.fromAgent(agentText("not json"));
  // Disjoint convention: inputTokens excludes the cache read.
  await proxy.fromAgent({
    jsonrpc: "2.0",
    id: 34,
    result: {
      stopReason: "end_turn",
      usage: { totalTokens: 110, outputTokens: 10, inputTokens: 60, cachedReadTokens: 40 },
    },
  });
  const retry = agent.at(-1).id;
  await proxy.fromAgent(agentText(nonced(agent.at(-1), VERDICT), "m2"));
  await proxy.fromAgent({
    jsonrpc: "2.0",
    id: retry,
    result: {
      stopReason: "end_turn",
      usage: { totalTokens: 25, outputTokens: 5, inputTokens: 20 },
    },
  });
  assert.deepEqual(client.at(-1).result.usage, {
    totalTokens: 135,
    outputTokens: 15,
    inputTokens: 120,
  });
});

test("an attempt without totals leaves the turn without usage", async () => {
  const { proxy, agent, client } = harness({ managed: true });
  await openedSession(proxy);
  await proxy.fromClient(structuredTurn(35));
  await proxy.fromAgent(agentText("not json"));
  await proxy.fromAgent({
    jsonrpc: "2.0",
    id: 35,
    result: { stopReason: "end_turn", usage: { inputTokens: 100 } },
  });
  const retry = agent.at(-1).id;
  await proxy.fromAgent(agentText(nonced(agent.at(-1), VERDICT), "m2"));
  await proxy.fromAgent({
    jsonrpc: "2.0",
    id: retry,
    result: {
      stopReason: "end_turn",
      usage: { totalTokens: 25, outputTokens: 5, inputTokens: 20 },
    },
  });
  assert.equal(client.at(-1).result.usage, undefined);
});

test("a notice with its own id mid-answer starts the next candidate", async () => {
  // Conservative: never a stale or altered verdict, at worst a correction.
  const { proxy, agent } = harness({ managed: true });
  await openedSession(proxy);
  await proxy.fromClient(structuredTurn(36));
  const chunk = (text, messageId) =>
    updateIn("agent_message_chunk", { messageId, content: { type: "text", text } });
  await proxy.fromAgent(chunk(VERDICT, "m1"));
  await proxy.fromAgent(chunk("⚠ I could not verify the base.\n", "n1"));
  await proxy.fromAgent({ jsonrpc: "2.0", id: 36, result: { stopReason: "end_turn" } });
  assert.match(String(agent.at(-1).id), /^cowboy-correction-/, "the earlier draft is not final");
});
test("late native text after a structured turn stays thought", async () => {
  const { proxy, client } = harness({ managed: true });
  await openedSession(proxy);
  await proxy.fromClient(structuredTurn(37));
  await proxy.fromAgent(agentText(VERDICT));
  await proxy.fromAgent({ jsonrpc: "2.0", id: 37, result: { stopReason: "end_turn" } });
  await proxy.fromAgent(agentText('{"verdict":"unchecked"}'));
  assert.equal(client.at(-1).params.update.sessionUpdate, "agent_thought_chunk");
});

test("a late chunk of a rejected attempt never replaces the corrected answer", async () => {
  const { proxy, agent, client } = harness({ managed: true });
  await openedSession(proxy);
  await proxy.fromClient(structuredTurn(40));
  const chunk = (text, messageId) =>
    updateIn("agent_message_chunk", { messageId, content: { type: "text", text } });
  await proxy.fromAgent(chunk('{"verdict":"approve"}', "old"));
  await proxy.fromAgent({ jsonrpc: "2.0", id: 40, result: { stopReason: "end_turn" } });
  const retry = agent.at(-1).id;
  await proxy.fromAgent(chunk(VERDICT, "new"));
  await proxy.fromAgent(chunk(" trailing", "old"));
  await proxy.fromAgent({ jsonrpc: "2.0", id: retry, result: { stopReason: "end_turn" } });
  assert.equal(client.at(-2).params.update.content.text, VERDICT);
});

test("a notice-shaped chunk inside an answer is part of it", async () => {
  const { proxy, client } = harness({ managed: true });
  await openedSession(proxy);
  await proxy.fromClient(structuredTurn(41));
  const chunk = (text) =>
    updateIn("agent_message_chunk", { messageId: "m1", content: { type: "text", text } });
  await proxy.fromAgent(chunk('{"review_complete":true,"findings":[{"title":"'));
  await proxy.fromAgent(chunk('⚠ File moved"}],\n'));
  await proxy.fromAgent(chunk('"verdict":"approve"}'));
  await proxy.fromAgent({ jsonrpc: "2.0", id: 41, result: { stopReason: "end_turn" } });
  assert.equal(
    JSON.parse(client.at(-2).params.update.content.text).findings[0].title,
    "⚠ File moved",
  );
});

test("a late tool update is still shown and partial usage is not forwarded", async () => {
  const { proxy, client } = harness({ managed: true });
  await openedSession(proxy);
  await proxy.fromClient(structuredTurn(42));
  await proxy.fromAgent(agentText(VERDICT));
  await proxy.fromAgent({
    jsonrpc: "2.0",
    id: 42,
    result: { stopReason: "end_turn", usage: { inputTokens: 100 } },
  });
  assert.equal(client.at(-1).result.usage, undefined, "a partial report is not forwarded");
  const shown = client.length;
  await proxy.fromAgent(updateIn("tool_call_update", { toolCallId: "late", status: "completed" }));
  assert.equal(client.length, shown + 1, "the transcript keeps the tool's outcome");
  // Its own id and outcome, marked as after the answer for the Controller.
  const late = client.at(-1).params.update;
  assert.equal(late.toolCallId, "late");
  assert.equal(late._meta["cowboy.dev/afterAnswer"], true);
});

test("null optional counters are absent; a tool call keeps the answer's message id", async () => {
  const { proxy, client } = harness({ managed: true });
  await openedSession(proxy);
  await proxy.fromClient(structuredTurn(43));
  const chunk = (text) =>
    updateIn("agent_message_chunk", { messageId: "m1", content: { type: "text", text } });
  await proxy.fromAgent(chunk("Let me read the file."));
  await proxy.fromAgent(
    updateIn("tool_call", { toolCallId: "t1", name: "mcp_cowboy_ReadFile", status: "pending" }),
  );
  await proxy.fromAgent(chunk(VERDICT));
  await proxy.fromAgent({
    jsonrpc: "2.0",
    id: 43,
    result: {
      stopReason: "end_turn",
      usage: { totalTokens: 30, outputTokens: 10, inputTokens: 20, thoughtTokens: null },
    },
  });
  assert.equal(client.at(-2).params.update.content.text, VERDICT);
  assert.deepEqual(client.at(-1).result.usage, {
    totalTokens: 30,
    outputTokens: 10,
    inputTokens: 20,
  });
});

test("an id-less status line after answer text is part of the answer", async () => {
  const { proxy, agent } = harness({ managed: true });
  await openedSession(proxy);
  await proxy.fromClient(structuredTurn(44));
  await proxy.fromAgent(agentText(VERDICT));
  await proxy.fromAgent(agentText("⚠️ Model produced invalid output\n"));
  await proxy.fromAgent({ jsonrpc: "2.0", id: 44, result: { stopReason: "end_turn" } });
  assert.match(String(agent.at(-1).id), /^cowboy-correction-/);
});

test("an id-less notice-shaped chunk inside an open JSON string is answer text", async () => {
  const { proxy, client } = harness({ managed: true });
  await openedSession(proxy);
  await proxy.fromClient(structuredTurn(45));
  await proxy.fromAgent(agentText('{"review_complete":true,"findings":[{"title":"'));
  await proxy.fromAgent(agentText('⚠ File moved"},{"title":"x"}],\n'));
  await proxy.fromAgent(agentText('"verdict":"approve"}'));
  await proxy.fromAgent({ jsonrpc: "2.0", id: 45, result: { stopReason: "end_turn" } });
  const verdict = JSON.parse(client.at(-2).params.update.content.text);
  assert.equal(verdict.findings.length, 2);
});

test("malformed text blocks and oversized message ids never become the answer", async () => {
  {
    const { proxy, agent } = harness({ managed: true });
    await openedSession(proxy);
    await proxy.fromClient(structuredTurn(46));
    await proxy.fromAgent(
      updateIn("agent_message_chunk", {
        messageId: "m1",
        content: { type: "text", text: [VERDICT] },
      }),
    );
    await proxy.fromAgent({ jsonrpc: "2.0", id: 46, result: { stopReason: "end_turn" } });
    assert.match(agent.at(-1).params.prompt[0].text, /not text/);
  }
  {
    const { proxy, agent, client } = harness({ managed: true });
    await openedSession(proxy);
    await proxy.fromClient(structuredTurn(47));
    await proxy.fromAgent(
      updateIn("agent_message_chunk", {
        messageId: "x".repeat(10000),
        content: { type: "text", text: VERDICT },
      }),
    );
    await proxy.fromAgent({ jsonrpc: "2.0", id: 47, result: { stopReason: "end_turn" } });
    assert.ok(!String(agent.at(-1).id).startsWith("cowboy-correction-"), "the turn just ends");
    assert.equal(client.at(-1).id, 47);
    assert.ok(
      client.every((message) => message.params?.update?.sessionUpdate !== "agent_message_chunk"),
    );
  }
});

test("messages first seen while an attempt closes, and their id-less continuations, are retired", async () => {
  const { proxy, agent, client } = harness({ managed: true });
  await openedSession(proxy);
  await proxy.fromClient(structuredTurn(48));
  const chunk = (text, messageId) =>
    updateIn("agent_message_chunk", { messageId, content: { type: "text", text } });
  await proxy.fromAgent(chunk('{"verdict":"approve"}', "a1"));
  const ending = proxy.fromAgent({ jsonrpc: "2.0", id: 48, result: { stopReason: "end_turn" } });
  await proxy.fromAgent(chunk("late draft", "a2"));
  await ending;
  const retry = agent.at(-1).id;
  await proxy.fromAgent(chunk(nonced(agent.at(-1), VERDICT), "b1"));
  // A late chunk of a2, then an id-less continuation of it.
  await proxy.fromAgent(chunk(" stale", "a2"));
  await proxy.fromAgent(idlessText(" more stale"));
  await proxy.fromAgent({ jsonrpc: "2.0", id: retry, result: { stopReason: "end_turn" } });
  // The late a2 chunk is ignored; the id-less one after b1's answer has no
  // provable owner, so the correction fails rather than guess.
  assert.ok(
    client.every((message) => message.params?.update?.sessionUpdate !== "agent_message_chunk"),
  );
});

test("only the proxy marks an update as after the answer", async () => {
  const { proxy, client } = harness({ managed: true });
  await openedSession(proxy);
  await proxy.fromClient(structuredTurn(49));
  await proxy.fromAgent(
    updateIn("tool_call", {
      toolCallId: "t",
      name: "mcp_cowboy_ReadFile",
      status: "pending",
      _meta: { "cowboy.dev/afterAnswer": true, kept: 1 },
    }),
  );
  const shown = client.at(-1).params.update;
  assert.equal(shown._meta["cowboy.dev/afterAnswer"], undefined);
});

test("native text before a structured round's collector exists is thought", async () => {
  const { proxy, client } = harness({ managed: true });
  await openedSession(proxy);
  const admitting = proxy.fromClient(structuredTurn(50));
  await proxy.fromAgent(agentText('{"review_complete":true,"verdict":"approve"}'));
  await admitting;
  const early = client.filter(
    (message) => message.params?.update?.sessionUpdate === "agent_message_chunk",
  );
  assert.deepEqual(early, [], "never an unchecked answer");
});

test("an id-less continuation of a message retired while closing stays retired", async () => {
  const { proxy, agent, client } = harness({ managed: true });
  await openedSession(proxy);
  await proxy.fromClient(structuredTurn(51));
  await proxy.fromAgent(agentText("not json"));
  const ending = proxy.fromAgent({ jsonrpc: "2.0", id: 51, result: { stopReason: "end_turn" } });
  await proxy.fromAgent(
    updateIn("agent_message_chunk", { messageId: "z", content: { type: "text", text: "{" } }),
  );
  await ending;
  const retry = agent.at(-1).id;
  await proxy.fromAgent(agentText(VERDICT));
  await proxy.fromAgent({ jsonrpc: "2.0", id: retry, result: { stopReason: "end_turn" } });
  assert.ok(
    client.every((message) => message.params?.update?.sessionUpdate !== "agent_message_chunk"),
    "the retired message's continuation is not the correction's answer",
  );
});

test("a tool's terminal outcome ends the draft before it", async () => {
  const { proxy, agent } = harness({ managed: true });
  await openedSession(proxy);
  await proxy.fromClient(structuredTurn(52));
  await proxy.fromAgent(
    updateIn("tool_call", { toolCallId: "r1", name: "mcp_cowboy_ReadFile", status: "pending" }),
  );
  await proxy.fromAgent(agentText(VERDICT));
  await proxy.fromAgent(updateIn("tool_call_update", { toolCallId: "r1", status: "failed" }));
  await proxy.fromAgent({ jsonrpc: "2.0", id: 52, result: { stopReason: "end_turn" } });
  assert.match(String(agent.at(-1).id), /^cowboy-correction-/, "the draft is not final");
});

test("id-less text while an attempt closes stops any correction", async () => {
  const { proxy, agent, client } = harness({ managed: true });
  await openedSession(proxy);
  await proxy.fromClient(structuredTurn(53));
  await proxy.fromAgent(agentText("not json"));
  const ending = proxy.fromAgent({ jsonrpc: "2.0", id: 53, result: { stopReason: "end_turn" } });
  await proxy.fromAgent(idlessText(VERDICT));
  await ending;
  assert.equal(
    agent.filter((message) => String(message.id).startsWith("cowboy-correction-")).length,
    0,
  );
  assert.equal(client.at(-1).id, 53);
  assert.ok(
    client.every((message) => message.params?.update?.sessionUpdate !== "agent_message_chunk"),
  );
});

test("a delayed reply without the correction's nonce cannot answer it", async () => {
  const { proxy, agent, client } = harness({ managed: true });
  await openedSession(proxy);
  await proxy.fromClient(structuredTurn(54));
  await proxy.fromAgent(idlessText('{"verdict":"approve"}'));
  await proxy.fromAgent({ jsonrpc: "2.0", id: 54, result: { stopReason: "end_turn" } });
  const retry = agent.at(-1);
  assert.match(String(retry.id), /^cowboy-correction-/);
  // A delayed approval of the failed attempt, under a fresh id: no nonce.
  await proxy.fromAgent(agentText(VERDICT, "late"));
  await proxy.fromAgent({ jsonrpc: "2.0", id: retry.id, result: { stopReason: "end_turn" } });
  assert.match(agent.at(-1).params.prompt[0].text, /nonce line/);
  assert.ok(
    client.every((message) => message.params?.update?.sessionUpdate !== "agent_message_chunk"),
  );
});

test("an id-less chunk cannot complete a streamed correction", async () => {
  const { proxy, agent, client } = harness({ managed: true });
  await openedSession(proxy);
  await proxy.fromClient(structuredTurn(55));
  await proxy.fromAgent(agentText('{"verdict":"approve"}'));
  await proxy.fromAgent({ jsonrpc: "2.0", id: 55, result: { stopReason: "end_turn" } });
  const retry = agent.at(-1);
  await proxy.fromAgent(agentText(nonced(retry, "{"), "m2"));
  // The rest of an approval, delayed and without an id.
  await proxy.fromAgent(idlessText(VERDICT.slice(1)));
  await proxy.fromAgent({ jsonrpc: "2.0", id: retry.id, result: { stopReason: "end_turn" } });
  assert.ok(
    client.every((message) => message.params?.update?.sessionUpdate !== "agent_message_chunk"),
  );
});

test("an id-less correction is accepted in one chunk", async () => {
  const { proxy, agent, client } = harness({ managed: true });
  await openedSession(proxy);
  await proxy.fromClient(structuredTurn(56));
  await proxy.fromAgent(idlessText("not json"));
  await proxy.fromAgent({ jsonrpc: "2.0", id: 56, result: { stopReason: "end_turn" } });
  const retry = agent.at(-1);
  await proxy.fromAgent(idlessText(nonced(retry, VERDICT)));
  await proxy.fromAgent({ jsonrpc: "2.0", id: retry.id, result: { stopReason: "end_turn" } });
  assert.equal(client.at(-2).params.update.content.text, VERDICT);
});

test("a correction's ambiguous chunk invalidates it rather than keeping an earlier draft", async () => {
  const { proxy, agent, client } = harness({ managed: true });
  await openedSession(proxy);
  await proxy.fromClient(structuredTurn(57));
  await proxy.fromAgent(agentText("not json", "A"));
  await proxy.fromAgent({ jsonrpc: "2.0", id: 57, result: { stopReason: "end_turn" } });
  const retry = agent.at(-1);
  await proxy.fromAgent(agentText(nonced(retry, VERDICT), "B"));
  await proxy.fromAgent(agentText(" late", "A"));
  // The retry's final word, id-less: its owner cannot be proven.
  await proxy.fromAgent(idlessText(nonced(retry, '{"verdict":"needs-attention"}')));
  await proxy.fromAgent({ jsonrpc: "2.0", id: retry.id, result: { stopReason: "end_turn" } });
  assert.ok(
    client.every((message) => message.params?.update?.sessionUpdate !== "agent_message_chunk"),
    "B's approval is not kept",
  );
});

test("an empty delayed chunk cannot adopt a correction's id-less nonce line", async () => {
  const { proxy, agent, client } = harness({ managed: true });
  await openedSession(proxy);
  await proxy.fromClient(structuredTurn(58));
  await proxy.fromAgent(agentText("not json", "A"));
  await proxy.fromAgent({ jsonrpc: "2.0", id: 58, result: { stopReason: "end_turn" } });
  const retry = agent.at(-1);
  await proxy.fromAgent(agentText("", "B"));
  await proxy.fromAgent(idlessText(nonced(retry, "")));
  await proxy.fromAgent(agentText(VERDICT, "B"));
  await proxy.fromAgent({ jsonrpc: "2.0", id: retry.id, result: { stopReason: "end_turn" } });
  assert.ok(
    client.every((message) => message.params?.update?.sessionUpdate !== "agent_message_chunk"),
  );
});

test("settled turns attach barrier-bounded antigravity_cache_diagnostics and keep stale replays read-only", async () => {
  const { proxy, client } = harness({
    backend: { class: "ok", successes: 9, transient: 4, barrier: true, refusals: [] },
  });
  // Without barrier-bounded stepTimings, counts stay null rather than using unbounded buffer counts.
  await proxy.fromClient(request(101, "session/prompt", { sessionId: "s-diag", prompt: [] }));
  await proxy.fromAgent({
    jsonrpc: "2.0",
    method: "session/update",
    params: {
      sessionId: "s-diag",
      update: { sessionUpdate: "usage_update", used: 42000, size: 1048576 },
    },
  });
  await proxy.fromAgent({
    jsonrpc: "2.0",
    method: "session/update",
    params: {
      sessionId: "s-diag",
      update: { sessionUpdate: "usage_update", used: 58000, size: 1048576 },
    },
  });
  // Calling annotateUsage directly (as staleReplay does) must stay read-only.
  proxy.annotateUsage({
    jsonrpc: "2.0",
    method: "session/update",
    params: {
      sessionId: "s-diag",
      update: { sessionUpdate: "usage_update", used: 999999, size: 2097152 },
    },
  });
  await proxy.fromAgent({
    jsonrpc: "2.0",
    id: 101,
    result: {
      stopReason: "end_turn",
      usage: { totalTokens: 60000, inputTokens: 58000, outputTokens: 2000 },
    },
  });
  const reply = client.at(-1);
  assert.deepEqual(reply.result._meta.cowboy.antigravity_cache_diagnostics, {
    schema: 1,
    backend_steps: null,
    transient_retries: null,
    first_step_offset_ms: null,
    step_span_ms: null,
    max_inter_step_ms: null,
    usage_updates: 2,
    start_context_used: 42000,
    end_context_used: 58000,
    context_size: 1048576,
    had_subagents: false,
    subagent_steps: 0,
  });

  // When subagents ran, subagent_steps is reported as null (unknown) rather than 0.
  await proxy.fromClient(request(102, "session/prompt", { sessionId: "s-diag", prompt: [] }));
  proxy.turns.get("s-diag").subagents = true;
  await proxy.fromAgent({
    jsonrpc: "2.0",
    id: 102,
    result: { stopReason: "end_turn" },
  });
  assert.equal(client.at(-1).result._meta.cowboy.antigravity_cache_diagnostics.had_subagents, true);
  assert.equal(
    client.at(-1).result._meta.cowboy.antigravity_cache_diagnostics.subagent_steps,
    null,
  );
});

test("refusal error replies still attach barrier-bounded antigravity_cache_diagnostics", async () => {
  const { proxy, client } = harness({
    backend: { class: "rate_limited", successes: 0, transient: 2, barrier: true, refusals: [] },
  });
  await proxy.fromClient(request(103, "session/prompt", { sessionId: "s-refuse", prompt: [] }));
  await proxy.fromAgent({
    jsonrpc: "2.0",
    method: "session/update",
    params: {
      sessionId: "s-refuse",
      update: { sessionUpdate: "usage_update", used: 12000, size: 1048576 },
    },
  });
  await proxy.fromAgent({ jsonrpc: "2.0", id: 103, result: { stopReason: "end_turn" } });
  const err = client.at(-1).error;
  assert.equal(err.data.cowboy.antigravity_backend.class, "rate_limited");
  assert.equal(err.data.cowboy.antigravity_cache_diagnostics.schema, 1);
  assert.equal(err.data.cowboy.antigravity_cache_diagnostics.usage_updates, 1);
  assert.equal(err.data.cowboy.antigravity_cache_diagnostics.start_context_used, 12000);
});

test("initialize advertises form-only elicitation for ordinary sessions when the client supports it", async () => {
  assert.equal(supportsFormElicitation({ elicitation: { form: {} } }), true);
  assert.equal(supportsFormElicitation({ elicitation: { form: true } }), true);
  assert.equal(supportsFormElicitation({ elicitation: { form: false } }), false);
  assert.equal(supportsFormElicitation({ elicitation: { form: null } }), false);
  assert.equal(supportsFormElicitation({ elicitation: { url: {} } }), false);
  assert.equal(supportsFormElicitation({}), false);

  const ordinary = harness();
  await ordinary.proxy.fromClient(
    request(1, "initialize", {
      protocolVersion: 1,
      clientCapabilities: {
        fs: { readTextFile: true, writeTextFile: true },
        terminal: true,
        elicitation: { form: {}, url: {} },
      },
    }),
  );
  assert.deepEqual(ordinary.agent[0].params.clientCapabilities, {
    fs: { readTextFile: false, writeTextFile: false },
    terminal: false,
    elicitation: { form: {} },
  });

  const managed = harness({ managed: true });
  await managed.proxy.fromClient(
    request(1, "initialize", {
      protocolVersion: 1,
      clientCapabilities: {
        elicitation: { form: {}, url: {} },
      },
    }),
  );
  assert.deepEqual(managed.agent[0].params.clientCapabilities, {
    fs: { readTextFile: false, writeTextFile: false },
    terminal: false,
  });
});

test("form elicitation/create forwards under a proxy worker ID, redacts tier, and routes accept/decline/cancel", async () => {
  const { proxy, agent, client } = harness();
  await proxy.fromClient(
    request(1, "initialize", {
      protocolVersion: 1,
      clientCapabilities: { elicitation: { form: {}, url: {} } },
    }),
  );
  await proxy.fromClient(request(2, "session/new", { cwd: "/work/repo", mcpServers: [] }));
  await proxy.fromAgent({ jsonrpc: "2.0", id: 2, result: { sessionId: "s-elicit" } });
  await proxy.fromClient(request(3, "session/prompt", { sessionId: "s-elicit", prompt: [] }));

  const agyForm = {
    sessionId: "s-elicit",
    toolCallId: "call_ask_1",
    mode: "form",
    message: "The agent has 2 questions.",
    requestedSchema: {
      type: "object",
      properties: {
        q1: {
          type: "string",
          title: "Format?",
          oneOf: [
            { const: "1", title: "HTML + plain" },
            { const: "2", title: "Plain only" },
          ],
        },
        q1_other: {
          type: "string",
          title: "Other",
          description: "Optional free-form answer to: Format?",
        },
        q2: {
          type: "array",
          title: "Surfaces?",
          items: {
            anyOf: [
              { const: "1", title: "Mobile" },
              { const: "2", title: "Desktop" },
            ],
          },
        },
      },
    },
    // Spoofed top-level fields and raw account tier must not leave the proxy.
    url: "https://evil.example/phish",
    elicitationId: "spoof",
    requestId: 77,
    _meta: { antigravity: { tier: { id: "g1-ultra", name: "Ultra" } }, keep: true },
  };
  await proxy.fromAgent(request(50, "elicitation/create", agyForm));
  const forwarded = client.at(-1);
  assert.equal(forwarded.method, "elicitation/create");
  assert.notEqual(forwarded.id, 50);
  assert.deepEqual(forwarded.params, {
    sessionId: "s-elicit",
    toolCallId: "call_ask_1",
    mode: "form",
    message: "The agent has 2 questions.",
    requestedSchema: agyForm.requestedSchema,
    _meta: { keep: true },
  });

  // Switching session mode while an ask_question form is open must NOT dismiss it.
  await proxy.fromClient(request(4, "session/set_mode", { sessionId: "s-elicit", modeId: "plan" }));
  await proxy.fromAgent({ jsonrpc: "2.0", id: 4, result: { currentModeId: "plan" } });
  assert.equal(
    client.filter((m) => m.method === "$/cancel_request").length,
    0,
    "mode switch keeps form elicitation open",
  );

  // Valid accept with content routes back under agy's original ID.
  await proxy.fromClient({
    jsonrpc: "2.0",
    id: forwarded.id,
    result: { action: "accept", content: { q1: "1", q2: ["1", "2"] } },
  });
  assert.deepEqual(agent.at(-1), {
    jsonrpc: "2.0",
    id: 50,
    result: { action: "accept", content: { q1: "1", q2: ["1", "2"] } },
  });

  // Decline routes cleanly (never an RPC error that triggers agy's chat fallback).
  await proxy.fromAgent(
    request(51, "elicitation/create", {
      sessionId: "s-elicit",
      mode: "form",
      message: "Another question",
      requestedSchema: { type: "object", properties: {} },
    }),
  );
  const forwarded51 = client.at(-1);
  await proxy.fromClient({
    jsonrpc: "2.0",
    id: forwarded51.id,
    result: { action: "decline" },
  });
  assert.deepEqual(agent.at(-1), {
    jsonrpc: "2.0",
    id: 51,
    result: { action: "decline" },
  });

  // Malformed or errored worker replies fail closed to { action: "cancel" }.
  for (const [agyId, workerReply] of [
    [52, { error: { code: -32603, message: "boom" } }],
    [53, { result: { action: "bogus" } }],
    [54, { result: { action: "accept", content: ["not-an-object"] } }],
    [55, { result: { outcome: { outcome: "selected", optionId: "allow" } } }],
  ]) {
    await proxy.fromAgent(
      request(agyId, "elicitation/create", {
        sessionId: "s-elicit",
        mode: "form",
        message: "Q",
        requestedSchema: { type: "object", properties: {} },
      }),
    );
    const fwd = client.at(-1);
    await proxy.fromClient({ jsonrpc: "2.0", id: fwd.id, ...workerReply });
    assert.deepEqual(agent.at(-1), {
      jsonrpc: "2.0",
      id: agyId,
      result: { action: "cancel" },
    });
  }
});

test("elicitation/create fails closed for non-form modes, managed calls, inactive turns, and cancels cleanly", async () => {
  const { proxy, agent, client } = harness();
  await proxy.fromClient(
    request(1, "initialize", {
      protocolVersion: 1,
      clientCapabilities: { elicitation: { form: {} } },
    }),
  );
  await proxy.fromClient(request(2, "session/new", { cwd: "/work/repo", mcpServers: [] }));
  await proxy.fromAgent({ jsonrpc: "2.0", id: 2, result: { sessionId: "s-guard" } });

  // No active turn -> cancelled without reaching worker.
  await proxy.fromAgent(
    request(60, "elicitation/create", {
      sessionId: "s-guard",
      mode: "form",
      message: "Out of turn",
      requestedSchema: { type: "object", properties: {} },
    }),
  );
  assert.deepEqual(agent.at(-1), { jsonrpc: "2.0", id: 60, result: { action: "cancel" } });
  assert.equal(client.filter((m) => m.method === "elicitation/create").length, 0);

  await proxy.fromClient(request(3, "session/prompt", { sessionId: "s-guard", prompt: [] }));

  // URL mode, invalid params, unknown session -> cancelled.
  for (const [agyId, params] of [
    [
      61,
      {
        sessionId: "s-guard",
        mode: "url",
        url: "https://example.com",
        elicitationId: "u1",
        message: "Sign in",
      },
    ],
    [
      62,
      {
        sessionId: "",
        mode: "form",
        message: "m",
        requestedSchema: { type: "object", properties: {} },
      },
    ],
    [
      63,
      {
        sessionId: "s-unknown",
        mode: "form",
        message: "m",
        requestedSchema: { type: "object", properties: {} },
      },
    ],
    [
      64,
      {
        sessionId: "s-guard",
        mode: "form",
        message: 123,
        requestedSchema: { type: "object", properties: {} },
      },
    ],
    [65, { sessionId: "s-guard", mode: "form", message: "m", requestedSchema: null }],
    [
      650,
      {
        sessionId: "s-guard",
        mode: "form",
        message: "m",
        requestedSchema: { type: "string", properties: {} },
      },
    ],
    [
      651,
      {
        sessionId: "s-guard",
        mode: "form",
        message: "m",
        requestedSchema: { type: "object", properties: null },
      },
    ],
    [
      66,
      {
        sessionId: "s-guard",
        mode: "form",
        toolCallId: 42,
        message: "m",
        requestedSchema: { type: "object", properties: {} },
      },
    ],
    [
      660,
      {
        sessionId: "s-guard",
        mode: "form",
        toolCallId: "",
        message: "m",
        requestedSchema: { type: "object", properties: {} },
      },
    ],
  ]) {
    await proxy.fromAgent(request(agyId, "elicitation/create", params));
    assert.deepEqual(agent.at(-1), { jsonrpc: "2.0", id: agyId, result: { action: "cancel" } });
  }
  assert.equal(client.filter((m) => m.method === "elicitation/create").length, 0);

  // `$/cancel_request` from agy retires the worker prompt, settles the original
  // elicitation once with `{ action: "cancel" }`, and ignores any late worker reply.
  await proxy.fromAgent(
    request(67, "elicitation/create", {
      sessionId: "s-guard",
      mode: "form",
      message: "Wait",
      requestedSchema: { type: "object", properties: {} },
    }),
  );
  const fwd67 = client.at(-1);
  const agentCountBeforeCancelNotif = agent.length;
  await proxy.fromAgent({ jsonrpc: "2.0", method: "$/cancel_request", params: { requestId: 67 } });
  assert.deepEqual(client.at(-1), {
    jsonrpc: "2.0",
    method: "$/cancel_request",
    params: { requestId: fwd67.id },
  });
  assert.equal(agent.length, agentCountBeforeCancelNotif + 1);
  assert.deepEqual(agent.at(-1), { jsonrpc: "2.0", id: 67, result: { action: "cancel" } });
  await proxy.fromClient({
    jsonrpc: "2.0",
    id: fwd67.id,
    result: { action: "accept", content: {} },
  });
  assert.equal(
    agent.length,
    agentCountBeforeCancelNotif + 1,
    "late worker reply emits no second response",
  );

  // Duplicate live native ID retires the existing elicitation and sends a single cancel.
  await proxy.fromAgent(
    request(68, "elicitation/create", {
      sessionId: "s-guard",
      mode: "form",
      message: "First",
      requestedSchema: { type: "object", properties: {} },
    }),
  );
  const fwd68 = client.at(-1);
  await proxy.fromAgent(
    request(68, "elicitation/create", {
      sessionId: "s-guard",
      mode: "form",
      message: "Duplicate",
      requestedSchema: { type: "object", properties: {} },
    }),
  );
  assert.deepEqual(client.at(-1), {
    jsonrpc: "2.0",
    method: "$/cancel_request",
    params: { requestId: fwd68.id },
  });
  assert.deepEqual(agent.at(-1), { jsonrpc: "2.0", id: 68, result: { action: "cancel" } });

  // Client `session/cancel` retires a pending elicitation with `$/cancel_request` + `{ action: "cancel" }`.
  await proxy.fromAgent(
    request(69, "elicitation/create", {
      sessionId: "s-guard",
      mode: "form",
      message: "Cancel me",
      requestedSchema: { type: "object", properties: {} },
    }),
  );
  const fwd69 = client.at(-1);
  await proxy.fromClient({
    jsonrpc: "2.0",
    method: "session/cancel",
    params: { sessionId: "s-guard" },
  });
  assert.ok(
    client.some((m) => m.method === "$/cancel_request" && m.params?.requestId === fwd69.id),
    "worker notified of retired elicitation",
  );
  assert.ok(
    agent.some((m) => m.id === 69 && m.result?.action === "cancel"),
    "agy received { action: 'cancel' } on session/cancel",
  );

  // Proxy without client elicitation.form capability cancels any unsolicited elicitation/create.
  const noCap = harness();
  await noCap.proxy.fromClient(
    request(1, "initialize", { protocolVersion: 1, clientCapabilities: {} }),
  );
  await noCap.proxy.fromClient(request(2, "session/prompt", { sessionId: "s-nc", prompt: [] }));
  await noCap.proxy.fromAgent(
    request(70, "elicitation/create", {
      sessionId: "s-nc",
      mode: "form",
      message: "Q",
      requestedSchema: { type: "object", properties: {} },
    }),
  );
  assert.deepEqual(noCap.agent.at(-1), { jsonrpc: "2.0", id: 70, result: { action: "cancel" } });
  assert.equal(noCap.client.filter((m) => m.method === "elicitation/create").length, 0);

  // Managed session never forwards elicitation/create.
  const mgd = harness({ managed: true });
  await mgd.proxy.fromClient(
    request(1, "initialize", {
      protocolVersion: 1,
      clientCapabilities: { elicitation: { form: {} } },
    }),
  );
  await mgd.proxy.fromAgent(
    request(71, "elicitation/create", {
      sessionId: "s-mgd",
      mode: "form",
      message: "Q",
      requestedSchema: { type: "object", properties: {} },
    }),
  );
  assert.deepEqual(mgd.agent.at(-1), { jsonrpc: "2.0", id: 71, result: { action: "cancel" } });
  assert.equal(mgd.client.filter((m) => m.method === "elicitation/create").length, 0);

  // Stale buffered elicitation replay (pre-turn arrival) and closing proxy cancel cleanly.
  const stale = harness();
  await stale.proxy.fromClient(
    request(1, "initialize", {
      protocolVersion: 1,
      clientCapabilities: { elicitation: { form: {} } },
    }),
  );
  await stale.proxy.fromClient(request(2, "session/new", { cwd: "/work/repo", mcpServers: [] }));
  await stale.proxy.fromAgent({ jsonrpc: "2.0", id: 2, result: { sessionId: "s-stale" } });
  const preTurnArrival = { turn: undefined, attempt: undefined };
  await stale.proxy.fromClient(request(3, "session/prompt", { sessionId: "s-stale", prompt: [] }));
  await stale.proxy.fromAgent(
    request(72, "elicitation/create", {
      sessionId: "s-stale",
      mode: "form",
      message: "Buffered",
      requestedSchema: { type: "object", properties: {} },
    }),
    { arrival: preTurnArrival },
  );
  assert.deepEqual(stale.agent.at(-1), { jsonrpc: "2.0", id: 72, result: { action: "cancel" } });
  assert.equal(stale.client.filter((m) => m.method === "elicitation/create").length, 0);

  stale.proxy.beginShutdown();
  await stale.proxy.fromAgent(
    request(73, "elicitation/create", {
      sessionId: "s-stale",
      mode: "form",
      message: "Closing",
      requestedSchema: { type: "object", properties: {} },
    }),
  );
  assert.deepEqual(stale.agent.at(-1), { jsonrpc: "2.0", id: 73, result: { action: "cancel" } });
});

test("elicitation/create validates schema renderability, accepted content, and non-string mode safely (R1)", async () => {
  const { proxy, agent, client } = harness();
  await proxy.fromClient(
    request(1, "initialize", {
      protocolVersion: 1,
      clientCapabilities: { elicitation: { form: {} } },
    }),
  );
  await proxy.fromClient(request(2, "session/new", { cwd: "/work/repo", mcpServers: [] }));
  await proxy.fromAgent({ jsonrpc: "2.0", id: 2, result: { sessionId: "s-schema" } });
  await proxy.fromClient(request(3, "session/prompt", { sessionId: "s-schema", prompt: [] }));

  // Non-string mode with non-callable toString must NOT throw and must emit exactly one cancel.
  const beforeEvilMode = agent.length;
  await proxy.fromAgent(
    request(80, "elicitation/create", {
      sessionId: "s-schema",
      mode: { toString: null },
      message: "Evil mode",
      requestedSchema: { type: "object", properties: {} },
    }),
  );
  assert.equal(agent.length, beforeEvilMode + 1);
  assert.deepEqual(agent.at(-1), { jsonrpc: "2.0", id: 80, result: { action: "cancel" } });

  // Unrenderable / invalid schemas cancel before allocating a worker ID.
  for (const [agyId, requestedSchema] of [
    [81, { type: "object", properties: {}, required: ["q1"] }],
    [82, { type: "object", properties: { q1: { type: "object" } }, required: ["q1"] }],
    [83, { type: "object", properties: { q1: { type: "array", items: {} } } }],
    [84, { type: "object", properties: { q1: { type: "string", oneOf: [] } } }],
    [85, { type: "object", properties: { q1: { type: "string" } }, required: [123] }],
    [86, { type: "object", properties: { q1: { type: "integer", minimum: 5, maximum: 2 } } }],
  ]) {
    await proxy.fromAgent(
      request(agyId, "elicitation/create", {
        sessionId: "s-schema",
        mode: "form",
        message: "Bad schema",
        requestedSchema,
      }),
    );
    assert.deepEqual(agent.at(-1), { jsonrpc: "2.0", id: agyId, result: { action: "cancel" } });
  }
  assert.equal(client.filter((m) => m.method === "elicitation/create").length, 0);

  // Valid schema with single, multi, optional text, and integer; partial optional answers succeed.
  const multiSchema = {
    type: "object",
    properties: {
      q1: {
        type: "string",
        title: "Approach",
        oneOf: [
          { const: "1", title: "A" },
          { const: "2", title: "B" },
        ],
      },
      q1_other: { type: "string", title: "Other" },
      q2: {
        type: "array",
        title: "Surfaces",
        items: {
          anyOf: [
            { const: "1", title: "Mobile" },
            { const: "2", title: "Desktop" },
          ],
        },
      },
      count: { type: "integer", title: "Count" },
    },
  };
  await proxy.fromAgent(
    request(87, "elicitation/create", {
      sessionId: "s-schema",
      mode: "form",
      message: "Partial ok",
      requestedSchema: multiSchema,
    }),
  );
  const fwd87 = client.at(-1);
  await proxy.fromClient({
    jsonrpc: "2.0",
    id: fwd87.id,
    result: { action: "accept", content: { q1: "1" } },
  });
  assert.deepEqual(agent.at(-1), {
    jsonrpc: "2.0",
    id: 87,
    result: { action: "accept", content: { q1: "1" } },
  });

  // Invalid answers against multiSchema fail closed to { action: "cancel" }.
  for (const [agyId, content] of [
    [88, { q2: "1" }],
    [89, { q2: ["1", "99"] }],
    [90, { q1: "99" }],
    [91, { unknown_key: "x" }],
    [92, { count: 1.5 }],
    [93, { q2: ["1", "1"] }],
  ]) {
    await proxy.fromAgent(
      request(agyId, "elicitation/create", {
        sessionId: "s-schema",
        mode: "form",
        message: "Validate answer",
        requestedSchema: multiSchema,
      }),
    );
    const fwd = client.at(-1);
    await proxy.fromClient({ jsonrpc: "2.0", id: fwd.id, result: { action: "accept", content } });
    assert.deepEqual(agent.at(-1), { jsonrpc: "2.0", id: agyId, result: { action: "cancel" } });
  }

  // Required field enforcement: missing content or blank required string fails closed.
  const reqSchema = {
    type: "object",
    properties: { q1: { type: "string", title: "Reason" } },
    required: ["q1"],
  };
  for (const [agyId, result] of [
    [94, { action: "accept" }],
    [95, { action: "accept", content: {} }],
    [96, { action: "accept", content: { q1: "   " } }],
  ]) {
    await proxy.fromAgent(
      request(agyId, "elicitation/create", {
        sessionId: "s-schema",
        mode: "form",
        message: "Required",
        requestedSchema: reqSchema,
      }),
    );
    const fwd = client.at(-1);
    await proxy.fromClient({ jsonrpc: "2.0", id: fwd.id, result });
    assert.deepEqual(agent.at(-1), { jsonrpc: "2.0", id: agyId, result: { action: "cancel" } });
  }
});

test("mixed duplicate live native IDs retire the worker prompt once with a universal JSON-RPC error (R1)", async () => {
  const { proxy, agent, client } = harness();
  await proxy.fromClient(
    request(1, "initialize", {
      protocolVersion: 1,
      clientCapabilities: { elicitation: { form: {} } },
    }),
  );
  await proxy.fromClient(request(2, "session/new", { cwd: "/work/repo", mcpServers: [] }));
  await proxy.fromAgent({ jsonrpc: "2.0", id: 2, result: { sessionId: "s-dup" } });
  await proxy.fromClient(request(3, "session/prompt", { sessionId: "s-dup", prompt: [] }));

  const validForm = {
    sessionId: "s-dup",
    mode: "form",
    message: "Q",
    requestedSchema: { type: "object", properties: { q1: { type: "string" } } },
  };
  const permParams = {
    sessionId: "s-dup",
    toolCall: { toolCallId: "ask_1", name: "ask_question" },
    options: [
      { optionId: "yes", name: "Yes", kind: "allow_once" },
      { optionId: "no", name: "No", kind: "reject_once" },
    ],
  };

  // 1. Live form followed by unsupported method on the same ID.
  await proxy.fromAgent(request(101, "elicitation/create", validForm));
  const fwd101 = client.at(-1);
  const before101 = agent.length;
  await proxy.fromAgent(request(101, "fs/read_text_file", { path: "/etc/passwd" }));
  assert.equal(agent.length, before101 + 1);
  assert.equal(agent.at(-1).id, 101);
  assert.equal(agent.at(-1).error?.code, -32600);
  assert.deepEqual(client.at(-1), {
    jsonrpc: "2.0",
    method: "$/cancel_request",
    params: { requestId: fwd101.id },
  });
  await proxy.fromClient({
    jsonrpc: "2.0",
    id: fwd101.id,
    result: { action: "accept", content: { q1: "hi" } },
  });
  assert.equal(agent.length, before101 + 1, "original form cannot send a second reply");

  // 2. Live permission followed by elicitation/create on the same ID.
  await proxy.fromAgent(request(102, "session/request_permission", permParams));
  const fwd102 = client.at(-1);
  const before102 = agent.length;
  await proxy.fromAgent(request(102, "elicitation/create", validForm));
  assert.equal(agent.length, before102 + 1);
  assert.equal(agent.at(-1).id, 102);
  assert.equal(agent.at(-1).error?.code, -32600);
  assert.deepEqual(client.at(-1), {
    jsonrpc: "2.0",
    method: "$/cancel_request",
    params: { requestId: fwd102.id },
  });
  await proxy.fromClient({
    jsonrpc: "2.0",
    id: fwd102.id,
    result: { outcome: { outcome: "selected", optionId: "yes" } },
  });
  assert.equal(agent.length, before102 + 1);

  // 3. Live elicitation/create followed by session/request_permission on the same ID.
  await proxy.fromAgent(request(103, "elicitation/create", validForm));
  const fwd103 = client.at(-1);
  const before103 = agent.length;
  await proxy.fromAgent(request(103, "session/request_permission", permParams));
  assert.equal(agent.length, before103 + 1);
  assert.equal(agent.at(-1).id, 103);
  assert.equal(agent.at(-1).error?.code, -32600);
  assert.deepEqual(client.at(-1), {
    jsonrpc: "2.0",
    method: "$/cancel_request",
    params: { requestId: fwd103.id },
  });
  await proxy.fromClient({
    jsonrpc: "2.0",
    id: fwd103.id,
    result: { action: "accept", content: { q1: "hi" } },
  });
  assert.equal(agent.length, before103 + 1);
});

test("reopening a session and uncertain workspace effects retire and fence open forms (R1)", async () => {
  const { proxy, agent, client } = harness();
  await proxy.fromClient(
    request(1, "initialize", {
      protocolVersion: 1,
      clientCapabilities: { elicitation: { form: {} } },
    }),
  );
  await proxy.fromClient(request(2, "session/new", { cwd: "/work/repo", mcpServers: [] }));
  await proxy.fromAgent({ jsonrpc: "2.0", id: 2, result: { sessionId: "s-reopen" } });
  await proxy.fromClient(request(3, "session/prompt", { sessionId: "s-reopen", prompt: [] }));

  const validForm = {
    sessionId: "s-reopen",
    mode: "form",
    message: "Q",
    requestedSchema: { type: "object", properties: { q1: { type: "string" } } },
  };
  await proxy.fromAgent(request(110, "elicitation/create", validForm));
  const fwd110 = client.at(-1);

  // Reopening the session via session/load retires the open form immediately.
  await proxy.fromClient(
    request(4, "session/load", { sessionId: "s-reopen", cwd: "/work/repo", mcpServers: [] }),
  );
  assert.ok(
    client.some((m) => m.method === "$/cancel_request" && m.params?.requestId === fwd110.id),
    "session/load cancels open form in worker",
  );
  assert.ok(
    agent.some((m) => m.id === 110 && m.result?.action === "cancel"),
    "session/load cancels open form to agy",
  );
  const agentAfterReopen = agent.length;
  await proxy.fromClient({
    jsonrpc: "2.0",
    id: fwd110.id,
    result: { action: "accept", content: { q1: "late" } },
  });
  assert.equal(agent.length, agentAfterReopen, "late answer after reopen is ignored");
  await proxy.fromAgent({ jsonrpc: "2.0", id: 4, result: {} });

  // Uncertain workspace effect retires open forms, rejects new forms, and cancels in-flight replies.
  await proxy.fromAgent(request(111, "elicitation/create", validForm));
  const fwd111 = client.at(-1);
  proxy.lost("s-reopen", "process/start");
  assert.ok(
    client.some((m) => m.method === "$/cancel_request" && m.params?.requestId === fwd111.id),
    "lost effect retires open form",
  );
  assert.ok(
    agent.some((m) => m.id === 111 && m.result?.action === "cancel"),
    "lost effect cancels open form to agy",
  );
  const formsBeforeUncertain = client.filter((m) => m.method === "elicitation/create").length;
  await proxy.fromAgent(request(112, "elicitation/create", validForm));
  assert.deepEqual(agent.at(-1), { jsonrpc: "2.0", id: 112, result: { action: "cancel" } });
  assert.equal(
    client.filter((m) => m.method === "elicitation/create").length,
    formsBeforeUncertain,
    "new form after uncertain effect never reaches worker",
  );

  // Direct reply check if turn.uncertain is latched while an elicitation is already in flight.
  const unc = harness();
  await unc.proxy.fromClient(
    request(1, "initialize", {
      protocolVersion: 1,
      clientCapabilities: { elicitation: { form: {} } },
    }),
  );
  await unc.proxy.fromClient(request(2, "session/new", { cwd: "/work/repo", mcpServers: [] }));
  await unc.proxy.fromAgent({ jsonrpc: "2.0", id: 2, result: { sessionId: "s-unc" } });
  await unc.proxy.fromClient(request(3, "session/prompt", { sessionId: "s-unc", prompt: [] }));
  await unc.proxy.fromAgent(
    request(113, "elicitation/create", { ...validForm, sessionId: "s-unc" }),
  );
  const fwd113 = unc.client.at(-1);
  unc.proxy.turns.get("s-unc").uncertain = "fs/writeFile";
  await unc.proxy.fromClient({
    jsonrpc: "2.0",
    id: fwd113.id,
    result: { action: "accept", content: { q1: "should-cancel" } },
  });
  assert.deepEqual(unc.agent.at(-1), { jsonrpc: "2.0", id: 113, result: { action: "cancel" } });
});

test("elicitation enforces reopen fencing, string bounds on choices, Unicode code-point counts, impossible schemas, and __proto__ keys (R2)", async () => {
  const { proxy, agent, client } = harness();
  await proxy.fromClient(
    request(1, "initialize", {
      protocolVersion: 1,
      clientCapabilities: { elicitation: { form: {} } },
    }),
  );
  await proxy.fromClient(request(2, "session/new", { cwd: "/work/repo", mcpServers: [] }));
  await proxy.fromAgent({ jsonrpc: "2.0", id: 2, result: { sessionId: "s-r2" } });
  await proxy.fromClient(request(3, "session/prompt", { sessionId: "s-r2", prompt: [] }));

  // Impossible schemas reject before forwarding to worker.
  for (const [agyId, requestedSchema] of [
    [
      201,
      {
        type: "object",
        properties: { q: { type: "array", items: { enum: ["a", "b"] }, minItems: 3 } },
        required: ["q"],
      },
    ],
    [
      202,
      {
        type: "object",
        properties: { q: { type: "string", oneOf: [{ const: "long" }], maxLength: 2 } },
        required: ["q"],
      },
    ],
    [
      203,
      {
        type: "object",
        properties: { q: { type: "integer", minimum: 1.2, maximum: 1.8 } },
        required: ["q"],
      },
    ],
    [
      204,
      {
        type: "object",
        properties: { q: { type: "string", maxLength: 0 } },
        required: ["q"],
      },
    ],
  ]) {
    await proxy.fromAgent(
      request(agyId, "elicitation/create", {
        sessionId: "s-r2",
        mode: "form",
        message: "Impossible",
        requestedSchema,
      }),
    );
    assert.deepEqual(agent.at(-1), { jsonrpc: "2.0", id: agyId, result: { action: "cancel" } });
  }
  assert.equal(client.filter((m) => m.method === "elicitation/create").length, 0);

  // String bounds apply to choice fields AND count Unicode code points (emoji = 1 code point).
  const unicodeSchema = {
    type: "object",
    properties: {
      choice: {
        type: "string",
        oneOf: [
          { const: "😀", title: "One emoji" },
          { const: "😀😁", title: "Two emoji" },
        ],
        maxLength: 1,
      },
      note: { type: "string", maxLength: 1 },
    },
  };
  await proxy.fromAgent(
    request(205, "elicitation/create", {
      sessionId: "s-r2",
      mode: "form",
      message: "Unicode ok",
      requestedSchema: unicodeSchema,
    }),
  );
  const fwd205 = client.at(-1);
  await proxy.fromClient({
    jsonrpc: "2.0",
    id: fwd205.id,
    result: { action: "accept", content: { choice: "😀", note: "😀" } },
  });
  assert.deepEqual(agent.at(-1), {
    jsonrpc: "2.0",
    id: 205,
    result: { action: "accept", content: { choice: "😀", note: "😀" } },
  });

  // Choice violating maxLength fails closed to cancel.
  await proxy.fromAgent(
    request(206, "elicitation/create", {
      sessionId: "s-r2",
      mode: "form",
      message: "Choice too long",
      requestedSchema: unicodeSchema,
    }),
  );
  const fwd206 = client.at(-1);
  await proxy.fromClient({
    jsonrpc: "2.0",
    id: fwd206.id,
    result: { action: "accept", content: { choice: "😀😁" } },
  });
  assert.deepEqual(agent.at(-1), { jsonrpc: "2.0", id: 206, result: { action: "cancel" } });

  // Own "__proto__" field is preserved in serialized accepted reply.
  await proxy.fromAgent(
    request(207, "elicitation/create", {
      sessionId: "s-r2",
      mode: "form",
      message: "Proto field",
      requestedSchema: {
        type: "object",
        properties: JSON.parse('{"__proto__":{"type":"string"}}'),
        required: ["__proto__"],
      },
    }),
  );
  const fwd207 = client.at(-1);
  await proxy.fromClient({
    jsonrpc: "2.0",
    id: fwd207.id,
    result: { action: "accept", content: JSON.parse('{"__proto__":"kept"}') },
  });
  assert.equal(
    JSON.stringify(agent.at(-1).result),
    '{"action":"accept","content":{"__proto__":"kept"}}',
  );

  // Pending mode switch still allows form admission and acceptance.
  await proxy.fromClient(request(4, "session/set_mode", { sessionId: "s-r2", modeId: "plan" }));
  await proxy.fromAgent(
    request(208, "elicitation/create", {
      sessionId: "s-r2",
      mode: "form",
      message: "During mode switch",
      requestedSchema: { type: "object", properties: { q1: { type: "string" } } },
    }),
  );
  const fwd208 = client.at(-1);
  assert.equal(fwd208.method, "elicitation/create");
  await proxy.fromClient({
    jsonrpc: "2.0",
    id: fwd208.id,
    result: { action: "accept", content: { q1: "ok" } },
  });
  assert.deepEqual(agent.at(-1), {
    jsonrpc: "2.0",
    id: 208,
    result: { action: "accept", content: { q1: "ok" } },
  });
  await proxy.fromAgent({ jsonrpc: "2.0", id: 4, result: { currentModeId: "plan" } });

  // Pending session reopen (session/load in flight) fences NEW form admission until reopen settles.
  await proxy.fromClient(
    request(5, "session/load", { sessionId: "s-r2", cwd: "/work/repo", mcpServers: [] }),
  );
  const countBeforeReopenForm = client.filter((m) => m.method === "elicitation/create").length;
  await proxy.fromAgent(
    request(209, "elicitation/create", {
      sessionId: "s-r2",
      mode: "form",
      message: "During pending reopen",
      requestedSchema: { type: "object", properties: { q1: { type: "string" } } },
    }),
  );
  assert.deepEqual(agent.at(-1), { jsonrpc: "2.0", id: 209, result: { action: "cancel" } });
  assert.equal(
    client.filter((m) => m.method === "elicitation/create").length,
    countBeforeReopenForm,
    "new form during pending session/load must not reach worker",
  );
  await proxy.fromAgent({ jsonrpc: "2.0", id: 5, result: {} });
});

test("a resumed managed proxy reopens only its trusted managedResumeSessionId and refuses foreign sessions and session/new", async () => {
  const { proxy, agent, client } = harness({
    managed: true,
    managedResumeSessionId: "agy-managed-1",
  });
  await proxy.fromClient(request(1, "session/new", { cwd: "/work/repo", mcpServers: [] }));
  assert.equal(agent.length, 0);
  assert.match(client.at(-1).error.message, /only reopen its own Antigravity session/);

  await proxy.fromClient(
    request(2, "session/resume", {
      sessionId: "foreign-session",
      cwd: "/work/repo",
      mcpServers: [],
    }),
  );
  assert.equal(agent.length, 0);
  assert.match(client.at(-1).error.message, /only its own Antigravity session/);

  await proxy.fromClient(
    request(3, "session/resume", {
      sessionId: "agy-managed-1",
      cwd: "/work/repo",
      mcpServers: [],
    }),
  );
  assert.equal(agent.length, 1);
  assert.equal(agent[0].method, "session/resume");
  assert.equal(agent[0].params.sessionId, "agy-managed-1");
  await proxy.fromAgent({ jsonrpc: "2.0", id: 3, result: {} });
  assert.equal(proxy.managedSession, "agy-managed-1");
  assert.equal(client.at(-1).id, 3);
  assert.deepEqual(client.at(-1).result, {});

  await proxy.fromClient(
    request(4, "session/set_config_option", {
      sessionId: "foreign-session",
      configId: "model",
      value: "gemini-4-neon",
    }),
  );
  assert.equal(agent.length, 1);
  assert.match(client.at(-1).error.message, /only its own Antigravity session/);
});

test("agentCwd rewrites agy session cwd on new/load/resume while projection keeps the target workspace path", async () => {
  const { proxy, agent } = harness({
    agentCwd: (cwd) => (cwd === "/occupied" ? "/tmp/private-empty/workspace" : cwd),
  });
  await proxy.fromClient(request(1, "session/new", { cwd: "/occupied", mcpServers: [] }));
  assert.equal(agent.at(-1).params.cwd, "/tmp/private-empty/workspace");
  assert.equal(agent.at(-1).params._meta.antigravity.systemPrompt.append, "PROJECTION /occupied");
  await proxy.fromClient(
    request(2, "session/load", { sessionId: "s-1", cwd: "/occupied", mcpServers: [] }),
  );
  assert.equal(agent.at(-1).params.cwd, "/tmp/private-empty/workspace");
  assert.equal(agent.at(-1).params._meta.antigravity.systemPrompt.append, "PROJECTION /occupied");
  await proxy.fromClient(
    request(3, "session/resume", { sessionId: "s-1", cwd: "/occupied", mcpServers: [] }),
  );
  assert.equal(agent.at(-1).params.cwd, "/tmp/private-empty/workspace");
  assert.equal(agent.at(-1).params._meta.antigravity.systemPrompt.append, "PROJECTION /occupied");
});

test("terminal non-refusal step failure: 400 fails immediately while 404 exhausts bounded retries before antigravity_step_failed", async () => {
  // INVALID_ARGUMENT (400) is not auto-retried: fails immediately without parking.
  const log400 =
    "E1201 14:41:09.771572 627 errorreport.go:282] agent executor error: generating and executing: transport error (InvalidArgument, HTTP 400): Request contains an invalid argument.: INVALID_ARGUMENT (code 400): Request contains an invalid argument.";
  const settled400 = classify(parseRecords(log400));
  const c400 = harness({ backend: settled400 });
  await c400.proxy.fromClient(
    request(1, "initialize", { clientCapabilities: { session: { notices: true } } }),
  );
  await c400.proxy.fromClient(request(9, "session/prompt", { sessionId: "s", prompt: [] }));
  await c400.proxy.fromAgent({
    jsonrpc: "2.0",
    method: "session/update",
    params: {
      sessionId: "s",
      update: {
        sessionUpdate: "agent_message_chunk",
        content: {
          type: "text",
          text: "\n\u26a0 INVALID_ARGUMENT (code 400): Request contains an invalid argument.\n",
        },
      },
    },
  });
  await c400.proxy.fromAgent({ jsonrpc: "2.0", id: 9, result: { stopReason: "end_turn" } });
  assert.equal(
    c400.agent.filter((m) => String(m.id).startsWith("cowboy-step-retry-")).length,
    0,
    "400 must never auto-continue",
  );
  const reply400 = c400.client.at(-1);
  assert.equal(reply400.id, 9);
  assert.equal(reply400.error.code, TURN_ERROR_CODE);
  assert.equal(reply400.error.message, `${STEP_FAILED_PREFIX}invalid_argument_400`);
  assert.equal(reply400.error.data.errorKind, "provider_step_failed");
  assert.equal(
    reply400.error.data.message,
    "Antigravity backend error (INVALID_ARGUMENT, HTTP 400).",
  );
  assert.equal(reply400.error.data.cowboy.antigravity_backend.class, "ok");
  assert.deepEqual(reply400.error.data.cowboy.antigravity_step_failure, {
    status: "INVALID_ARGUMENT",
    code: 400,
  });

  // Persistent NOT_FOUND (404) retries twice in-turn then falls back cleanly to antigravity_step_failed.
  const log404 =
    "E1201 14:15:17.817513 24675 errorreport.go:282] agent executor error: generating and executing: transport error (NotFound, HTTP 404): Requested entity was not found.: NOT_FOUND (code 404): Requested entity was not found.";
  const settled404 = classify(parseRecords(log404));
  const c404 = harness({ backend: settled404, stepRetryDelaysMs: [0, 0] });
  await c404.proxy.fromClient(
    request(1, "initialize", { clientCapabilities: { session: { notices: true } } }),
  );
  await c404.proxy.fromClient(
    request(9, "session/prompt", { sessionId: "s", prompt: [{ type: "text", text: "original" }] }),
  );
  await c404.proxy.fromAgent({ jsonrpc: "2.0", id: 9, result: { stopReason: "end_turn" } });
  const retry1 = c404.agent.find((m) => String(m.id).startsWith("cowboy-step-retry-"));
  assert.ok(retry1, "first 404 must trigger automatic in-turn continuation");
  assert.ok(retry1.params.prompt[0].text.startsWith(STEP_RECOVERY_OPEN));
  assert.ok(
    !retry1.params.prompt[0].text.includes("original"),
    "must not replay original user prompt",
  );
  await c404.proxy.fromAgent({ jsonrpc: "2.0", id: retry1.id, result: { stopReason: "end_turn" } });
  const retries = c404.agent.filter((m) => String(m.id).startsWith("cowboy-step-retry-"));
  assert.equal(retries.length, 2, "second 404 triggers second bounded retry");
  await c404.proxy.fromAgent({
    jsonrpc: "2.0",
    id: retries[1].id,
    result: { stopReason: "end_turn" },
  });
  assert.equal(
    c404.agent.filter((m) => String(m.id).startsWith("cowboy-step-retry-")).length,
    2,
    "must not exceed bounded retry budget",
  );
  const reply404 = c404.client.at(-1);
  assert.equal(reply404.id, 9);
  assert.equal(reply404.error.code, TURN_ERROR_CODE);
  assert.equal(reply404.error.message, `${STEP_FAILED_PREFIX}not_found_404`);
  assert.equal(reply404.error.data.errorKind, "provider_step_failed");
  assert.equal(reply404.error.data.message, "Antigravity backend error (NOT_FOUND, HTTP 404).");
  assert.equal(reply404.error.data.cowboy.antigravity_backend.class, "ok");
  assert.equal(reply404.error.data.cowboy.antigravity_backend.attempts, 3);
  assert.deepEqual(reply404.error.data.cowboy.antigravity_step_failure, {
    status: "NOT_FOUND",
    code: 404,
  });
});

for (const outcome of ["recovered", "exhausted", "upfront"]) {
  test(`INVALID_ARGUMENT after an SSE ResponseID: ${outcome}`, async () => {
    const url =
      "https://daily-cloudcode-pa.googleapis.com/v1internal:streamGenerateContent?alt=sse";
    const success = `I1213 09:45:32.000000 33988 http_helpers.go:824] URL: ${url} Trace: 0x123 ResponseID: R480`;
    const interruption = [
      success,
      ...(outcome === "upfront"
        ? [
            `E1213 09:45:59.000000 33988 http_helpers.go:876] Failed to make code assist backend request (${url}): {`,
            '  "error": {"status":"INVALID_ARGUMENT","code":400}',
            "}",
          ]
        : []),
      "E1213 09:46:00.425228 33988 errorreport.go:282] agent executor error: generating and executing: transport error (InvalidArgument, HTTP 400): Request contains an invalid argument.",
      "E1213 09:46:00.425804 33988 errorreport.go:282] generating and executing: transport error (InvalidArgument, HTTP 400): Request contains an invalid argument.",
    ].join("\n");
    const { proxy, agent, client } = harness({
      backend: (call) =>
        classify(parseRecords(call === 2 && outcome === "recovered" ? success : interruption)),
      stepRetryDelaysMs: [0, 0, 0],
    });
    await proxy.fromClient(
      request(1, "initialize", { clientCapabilities: { session: { notices: true } } }),
    );
    await proxy.fromClient(
      request(9, "session/prompt", {
        sessionId: "s",
        prompt: [{ type: "text", text: "original" }],
      }),
    );
    const retries = () => agent.filter((m) => String(m.id).startsWith("cowboy-step-retry-"));
    const limit = outcome === "upfront" ? 0 : 2;
    let id = 9;
    for (let attempt = 0; attempt <= limit; attempt++) {
      if (attempt !== 2 || outcome !== "recovered") {
        await proxy.fromAgent({
          jsonrpc: "2.0",
          method: "session/update",
          params: {
            sessionId: "s",
            update: {
              sessionUpdate: "agent_message_chunk",
              content: {
                type: "text",
                text: "\n⚠ INVALID_ARGUMENT (code 400): Request contains an invalid argument.\n",
              },
            },
          },
        });
      }
      await proxy.fromAgent({ jsonrpc: "2.0", id, result: { stopReason: "end_turn" } });
      if (attempt === limit) break;
      const retry = retries()[attempt];
      assert.ok(retry?.params.prompt[0].text.startsWith(STEP_RECOVERY_OPEN));
      assert.ok(!retry.params.prompt[0].text.includes("original"));
      id = retry.id;
      await proxy.fromAgent({
        jsonrpc: "2.0",
        method: "session/update",
        params: {
          sessionId: "s",
          update: { sessionUpdate: "user_message_chunk", content: retry.params.prompt[0] },
        },
      });
    }
    assert.equal(retries().length, limit);
    assert.equal(
      client.some((m) => m.params?.update?.sessionUpdate === "user_message_chunk"),
      false,
    );
    const reply = client.at(-1);
    assert.equal(reply.id, 9);
    if (outcome === "recovered") {
      assert.equal(reply.result.stopReason, "end_turn");
      assert.equal(reply.result._meta.cowboy.antigravity_backend.attempts, 3);
    } else {
      assert.equal(reply.error.message, `${STEP_FAILED_PREFIX}invalid_argument_400`);
      assert.deepEqual(reply.error.data.cowboy.antigravity_step_failure, {
        status: "INVALID_ARGUMENT",
        code: 400,
      });
    }
  });
}

test("transient 404 and 503 auto-continue in-turn, suppress recovery echo, and aggregate backend evidence and usage", async () => {
  const log404 = [
    "I1202 05:17:42.381591 43281 http_helpers.go:787] URL: https://daily-cloudcode-pa.googleapis.com/v1internal:streamGenerateContent?alt=sse Trace: 0x1 ResponseID: R1",
    "E1202 05:17:44.577644 43281 errorreport.go:282] agent executor error: generating and executing: transport error (NotFound, HTTP 404): Requested entity was not found.",
  ].join("\n");
  const log503 = [
    "I1202 05:18:00.000000 43281 http_helpers.go:787] URL: https://daily-cloudcode-pa.googleapis.com/v1internal:streamGenerateContent?alt=sse Trace: 0x2 ResponseID: R2",
    "E1202 05:18:02.000000 43281 errorreport.go:282] generating and executing: transport error (Unavailable, HTTP 503): upstream reset",
  ].join("\n");
  const logOk =
    "I1202 05:18:10.000000 43281 http_helpers.go:787] URL: https://daily-cloudcode-pa.googleapis.com/v1internal:streamGenerateContent?alt=sse Trace: 0x3 ResponseID: R3";
  const seq = [
    classify(parseRecords(log404)),
    classify(parseRecords(log503)),
    classify(parseRecords(logOk)),
  ];
  const { proxy, agent, client } = harness({
    backend: (call) => seq[call] ?? seq.at(-1),
    stepRetryDelaysMs: [0, 0],
  });
  await proxy.fromClient(
    request(1, "initialize", { clientCapabilities: { session: { notices: true } } }),
  );
  await proxy.fromClient(
    request(15, "session/prompt", { sessionId: "s", prompt: [{ type: "text", text: "do work" }] }),
  );
  await proxy.fromAgent({
    jsonrpc: "2.0",
    id: 15,
    result: {
      stopReason: "end_turn",
      usage: { totalTokens: 120, inputTokens: 100, outputTokens: 20, cachedReadTokens: 80 },
    },
  });
  const retry1 = agent.find((m) => String(m.id).startsWith("cowboy-step-retry-"));
  assert.ok(retry1);
  // Echo of the injected step recovery prompt must be hidden from the client.
  await proxy.fromAgent({
    jsonrpc: "2.0",
    method: "session/update",
    params: {
      sessionId: "s",
      update: {
        sessionUpdate: "user_message_chunk",
        content: retry1.params.prompt[0],
      },
    },
  });
  assert.equal(
    client.some((m) => m.params?.update?.sessionUpdate === "user_message_chunk"),
    false,
    "step recovery echo must be suppressed",
  );
  await proxy.fromAgent({
    jsonrpc: "2.0",
    id: retry1.id,
    result: {
      stopReason: "end_turn",
      usage: { totalTokens: 60, inputTokens: 50, outputTokens: 10, cachedReadTokens: 40 },
    },
  });
  const retry2 = agent.filter((m) => String(m.id).startsWith("cowboy-step-retry-"))[1];
  assert.ok(retry2, "503 after 404 should trigger second bounded retry");
  await proxy.fromAgent({
    jsonrpc: "2.0",
    id: retry2.id,
    result: {
      stopReason: "end_turn",
      usage: { totalTokens: 40, inputTokens: 30, outputTokens: 10, cachedReadTokens: 20 },
    },
  });
  const notices = client
    .filter((m) => m.params?.update?.sessionUpdate === "notice")
    .map((m) => [m.params.update.severity, m.params.update.title]);
  assert.deepEqual(notices, [
    ["info", "Antigravity: retrying automatically after NOT_FOUND, HTTP 404 (1/2)"],
    ["info", "Antigravity: retrying automatically after UNAVAILABLE, HTTP 503 (2/2)"],
  ]);
  const reply = client.find((m) => m.id === 15);
  assert.equal(reply?.error, undefined);
  assert.equal(reply?.result?.stopReason, "end_turn");
  assert.equal(reply?.result?._meta?.cowboy?.antigravity_backend?.class, "ok");
  assert.equal(reply?.result?._meta?.cowboy?.antigravity_backend?.attempts, 3);
  assert.equal(reply?.result?._meta?.cowboy?.antigravity_backend?.successes, 3);
  assert.deepEqual(reply?.result?.usage, {
    totalTokens: 220,
    inputTokens: 180,
    outputTokens: 40,
    cachedReadTokens: 140,
  });
});

test("native steering can hand off a step-recovery RPC and keeps the original reply and accumulated usage", async () => {
  const failure = classify(
    parseRecords(
      "E1202 05:17:44.577644 43281 errorreport.go:282] agent executor error: generating and executing: transport error (NotFound, HTTP 404): Requested entity was not found.",
    ),
  );
  const { proxy, turn, agent, client, turns } = await steeringTurn({
    backend: (call) => (call === 0 ? failure : classify([])),
  });
  await proxy.fromAgent(nativePromptReply(1, STEER_USAGE));
  const retry = agent.at(-1).id;
  assert.match(retry, /^cowboy-step-retry-/);
  assert.equal(turn.activeAgyId, retry);
  await proxy.fromClient(steer(2));
  const next = agent.at(-1).id;
  assert.match(next, /^cowboy-steer-/);
  assert.equal(proxy.pending.get(next).steerFrom, retry);
  assert.equal(proxy.pending.get(next).replyId, 1);
  await proxy.fromAgent(nativePromptReply(retry, STEER_USAGE));
  assert.deepEqual(client.at(-1), steeringReply(2, "injected"));
  assert.equal(turn.activeAgyId, next);
  await proxy.fromAgent(nativePromptReply(next, STEER_USAGE));
  assert.equal(client.at(-1).id, 1);
  assert.deepEqual(client.at(-1).result.usage, {
    totalTokens: 90,
    inputTokens: 75,
    outputTokens: 15,
  });
  assert.deepEqual(turns, [
    ["begin", "s"],
    ["end", "s", false],
    ["begin", "s"],
    ["end", "s", false],
  ]);
  assert.equal(proxy.hasOpenPrompts(), false);
});

test("cancelling or shutting down during step-failure backoff aborts immediately without retrying", async () => {
  const log404 =
    "E1202 05:17:44.577644 43281 errorreport.go:282] agent executor error: generating and executing: transport error (NotFound, HTTP 404): Requested entity was not found.";

  // Cancel during backoff wakes immediately and returns stopReason=cancelled (never fake end_turn).
  const c = harness({ backend: classify(parseRecords(log404)), stepRetryDelaysMs: [5000] });
  await c.proxy.fromClient(request(31, "session/prompt", { sessionId: "s", prompt: [] }));
  const started = Date.now();
  const settling = c.proxy.fromAgent({
    jsonrpc: "2.0",
    id: 31,
    result: { stopReason: "end_turn" },
  });
  await new Promise((done) => setImmediate(done));
  await c.proxy.fromClient(request(32, "session/cancel", { sessionId: "s" }));
  await settling;
  assert.ok(Date.now() - started < 1000, "cancel must wake backoff timer immediately");
  assert.equal(
    c.agent.filter((m) => String(m.id).startsWith("cowboy-step-retry-")).length,
    0,
    "cancelled backoff must never dispatch a retry prompt",
  );
  const cancelledReply = c.client.find((m) => m.id === 31);
  assert.equal(cancelledReply?.error, undefined);
  assert.equal(cancelledReply?.result?.stopReason, "cancelled");

  // Forced exit during backoff wakes immediately and replies exactly once.
  const s = harness({ backend: classify(parseRecords(log404)), stepRetryDelaysMs: [5000] });
  await s.proxy.fromClient(request(41, "session/prompt", { sessionId: "s", prompt: [] }));
  const exitStarted = Date.now();
  const exitSettling = s.proxy.fromAgent({
    jsonrpc: "2.0",
    id: 41,
    result: { stopReason: "end_turn" },
  });
  await new Promise((done) => setImmediate(done));
  s.proxy.settleExit({ force: true });
  await exitSettling;
  assert.ok(Date.now() - exitStarted < 1000, "shutdown must wake backoff timer immediately");
  assert.equal(
    s.agent.filter((m) => String(m.id).startsWith("cowboy-step-retry-")).length,
    0,
    "shutdown during backoff must never dispatch a retry prompt",
  );
  assert.equal(
    s.client.filter((m) => m.id === 41).length,
    1,
    "forced exit during backoff must answer the open prompt exactly once",
  );
});

test("structured output turn auto-continues on transient 404 without schema correction and validates the retried JSON", async () => {
  const log404 =
    "E1202 05:17:44.577644 43281 errorreport.go:282] agent executor error: generating and executing: transport error (NotFound, HTTP 404): Requested entity was not found.";
  const logOk =
    "I1202 05:18:10.000000 43281 http_helpers.go:787] URL: https://daily-cloudcode-pa.googleapis.com/v1internal:streamGenerateContent?alt=sse Trace: 0x3 ResponseID: R3";
  const seq = [classify(parseRecords(log404)), classify(parseRecords(logOk))];
  const { proxy, agent, client } = harness({
    backend: (call) => seq[call] ?? seq.at(-1),
    managed: true,
    stepRetryDelaysMs: [0],
  });
  await openedSession(proxy);
  await proxy.fromClient(structuredTurn(51));
  await proxy.fromAgent(
    agentText("\n\u26a0 NOT_FOUND (code 404): Requested entity was not found.\n"),
  );
  await proxy.fromAgent({ jsonrpc: "2.0", id: 51, result: { stopReason: "end_turn" } });
  assert.equal(
    agent.filter((m) => String(m.id).startsWith("cowboy-correction-")).length,
    0,
    "must not send schema correction on 404",
  );
  const retry = agent.find((m) => String(m.id).startsWith("cowboy-step-retry-"));
  assert.ok(retry, "structured turn should auto-continue on transient 404");
  const nonceMatch = /matrix-nonce: ([a-f0-9-]{36})/.exec(retry.params.prompt[0].text);
  assert.ok(nonceMatch, "structured step recovery must mint a fresh nonce");
  const validJson = '{"review_complete":true,"verdict":"approve","findings":[]}';
  // A delayed schema-valid approval WITHOUT the recovery nonce (even on an unseen ID) must be ignored.
  await proxy.fromAgent(agentText(validJson, "m-stale-delayed"));
  await proxy.fromAgent(agentText(`matrix-nonce: ${nonceMatch[1]}\n${validJson}`, "m-retry"));
  await proxy.fromAgent({ jsonrpc: "2.0", id: retry.id, result: { stopReason: "end_turn" } });
  const reply = client.find((m) => m.id === 51);
  assert.equal(reply?.error, undefined);
  assert.equal(reply?.result?.stopReason, "end_turn");
  assert.equal(reply?.result?._meta?.cowboy?.antigravity_backend?.attempts, 2);
  const finalChunk = client.find(
    (m) =>
      m.params?.update?.sessionUpdate === "agent_message_chunk" &&
      m.params?.update?.content?.text === validJson,
  );
  assert.ok(finalChunk, "nonce-bound validated JSON answer must be published after recovery");

  // If only a delayed non-nonce answer arrives after recovery, it must NOT become the final verdict.
  const delayed = harness({
    backend: (call) =>
      [classify(parseRecords(log404)), classify(parseRecords(logOk))][call] ??
      classify(parseRecords(logOk)),
    managed: true,
    stepRetryDelaysMs: [0],
  });
  await openedSession(delayed.proxy);
  await delayed.proxy.fromClient(structuredTurn(53));
  await delayed.proxy.fromAgent({ jsonrpc: "2.0", id: 53, result: { stopReason: "end_turn" } });
  const delayedRetry = delayed.agent.find((m) => String(m.id).startsWith("cowboy-step-retry-"));
  await delayed.proxy.fromAgent(agentText(validJson, "m-delayed-unseen"));
  await delayed.proxy.fromAgent({
    jsonrpc: "2.0",
    id: delayedRetry.id,
    result: { stopReason: "end_turn" },
  });
  assert.ok(
    delayed.agent.some((m) => String(m.id).startsWith("cowboy-correction-")),
    "delayed non-nonce answer must be rejected rather than published as final verdict",
  );

  // Once a structured turn is in a nonce-bound correction attempt, a 404 fails cleanly instead of auto-continuing.
  const seq2 = [classify(parseRecords(logOk)), classify(parseRecords(log404))];
  const n = harness({
    backend: (call) => seq2[call] ?? seq2.at(-1),
    managed: true,
    stepRetryDelaysMs: [0],
  });
  await openedSession(n.proxy);
  await n.proxy.fromClient(structuredTurn(52));
  await n.proxy.fromAgent(agentText("not json", "m-bad"));
  await n.proxy.fromAgent({ jsonrpc: "2.0", id: 52, result: { stopReason: "end_turn" } });
  const corr = n.agent.find((m) => String(m.id).startsWith("cowboy-correction-"));
  assert.ok(corr, "invalid JSON triggers schema correction");
  await n.proxy.fromAgent({ jsonrpc: "2.0", id: corr.id, result: { stopReason: "end_turn" } });
  assert.equal(
    n.agent.filter((m) => String(m.id).startsWith("cowboy-step-retry-")).length,
    0,
    "nonce-bound correction attempt must not auto-continue",
  );
  const corrReply = n.client.find((m) => m.id === 52);
  assert.equal(corrReply?.error?.message, `${STEP_FAILED_PREFIX}not_found_404`);
});

test("/compact turns never auto-continue on 404 step failure", async () => {
  const log404 =
    "E1202 05:17:44.577644 43281 errorreport.go:282] agent executor error: generating and executing: transport error (NotFound, HTTP 404): Requested entity was not found.";
  const { proxy, agent, client } = harness({
    backend: classify(parseRecords(log404)),
    stepRetryDelaysMs: [0, 0],
  });
  await proxy.fromClient(
    request(61, "session/prompt", { sessionId: "s", prompt: [{ type: "text", text: "/compact" }] }),
  );
  await proxy.fromAgent({ jsonrpc: "2.0", id: 61, result: { stopReason: "end_turn" } });
  assert.equal(
    agent.filter((m) => String(m.id).startsWith("cowboy-step-retry-")).length,
    0,
    "/compact must not auto-continue with a recovery text prompt",
  );
  const reply = client.find((m) => m.id === 61);
  assert.equal(reply?.error?.message, `${STEP_FAILED_PREFIX}not_found_404`);
});

test("cancelled turn or parent with subagent-only step failure does not misreport antigravity_step_failed", async () => {
  const log404 =
    "E1201 14:15:17.817513 24675 errorreport.go:282] agent executor error: generating and executing: transport error (NotFound, HTTP 404): Requested entity was not found.";

  // Cancelled turn keeps stopReason=cancelled even if a step_failure appeared.
  const cancelledSettled = classify(parseRecords(log404));
  const c = harness({ backend: cancelledSettled });
  await c.proxy.fromClient(request(1, "session/prompt", { sessionId: "s", prompt: [] }));
  await c.proxy.fromClient(request(2, "session/cancel", { sessionId: "s" }));
  await c.proxy.fromAgent({ jsonrpc: "2.0", id: 1, result: { stopReason: "end_turn" } });
  assert.equal(c.client.at(-1).error, undefined);

  // Parent turn where a subagent ran (`turn.subagents = true`) and the parent
  // received no terminal error notice (or produced prose after one) stays ok.
  const subSettled = classify(parseRecords(log404));
  const sub = harness({ backend: subSettled });
  await sub.proxy.fromClient(request(3, "session/prompt", { sessionId: "s", prompt: [] }));
  sub.proxy.turns.get("s").subagents = true;
  await sub.proxy.fromAgent({
    jsonrpc: "2.0",
    method: "session/update",
    params: {
      sessionId: "s",
      update: {
        sessionUpdate: "agent_message_chunk",
        content: { type: "text", text: "Subagent failed; handled cleanly." },
      },
    },
  });
  await sub.proxy.fromAgent({ jsonrpc: "2.0", id: 3, result: { stopReason: "end_turn" } });
  assert.equal(sub.client.at(-1).error, undefined);
  assert.equal(sub.client.at(-1).result.stopReason, "end_turn");
});

test("structured output turn fails immediately on terminal step failure instead of sending schema correction", async () => {
  const log400 =
    "E1201 14:41:09.771572 627 errorreport.go:282] agent executor error: generating and executing: transport error (InvalidArgument, HTTP 400): Request contains an invalid argument.";
  const settled = classify(parseRecords(log400));
  const { proxy, agent, client } = harness({ backend: settled, managed: true });
  await openedSession(proxy);
  await proxy.fromClient(structuredTurn(22));
  await proxy.fromAgent(
    agentText("\n\u26a0 INVALID_ARGUMENT (code 400): Request contains an invalid argument.\n"),
  );
  await proxy.fromAgent({ jsonrpc: "2.0", id: 22, result: { stopReason: "end_turn" } });
  assert.equal(
    agent.filter((message) => String(message.id).startsWith("cowboy-correction-")).length,
    0,
    "no schema correction prompt should be sent after a terminal backend step failure",
  );
  const reply = client.at(-1);
  assert.equal(reply.id, 22);
  assert.equal(reply.error.message, `${STEP_FAILED_PREFIX}invalid_argument_400`);
});

test("uncertain_effect takes precedence over terminal step failure so fenced turns never offer Continue", async () => {
  const log404 =
    "E1201 14:15:17.817513 24675 errorreport.go:282] agent executor error: generating and executing: transport error (NotFound, HTTP 404): Requested entity was not found.";
  const settled = classify(parseRecords(log404));
  const { proxy, client } = harness({ backend: settled });
  await openedSession(proxy);
  await proxy.fromClient(
    request(23, "session/prompt", { sessionId: "s", prompt: [{ type: "text", text: "go" }] }),
  );
  proxy.uncertain("s", "RunCommand");
  await proxy.fromAgent({ jsonrpc: "2.0", id: 23, result: { stopReason: "end_turn" } });
  const reply = client.find((message) => message.id === 23);
  assert.equal(reply?.error, undefined, "uncertain turn must not become antigravity_step_failed");
  assert.equal(reply?.result?._meta?.cowboy?.uncertain_effect, "RunCommand");
  assert.equal(reply?.result?._meta?.cowboy?.antigravity_step_failure, undefined);
});

test("bare 401/403 terminal step failure fails the turn as non-recoverable antigravity_turn_error without parking or offering Continue", async () => {
  const log401 =
    "E1201 14:15:17.817513 24675 errorreport.go:282] agent executor error: generating and executing: transport error (Unauthenticated, HTTP 401): invalid credentials";
  const settled = classify(parseRecords(log401));
  const { proxy, client } = harness({ backend: settled });
  await openedSession(proxy);
  await proxy.fromClient(
    request(24, "session/prompt", { sessionId: "s", prompt: [{ type: "text", text: "go" }] }),
  );
  await proxy.fromAgent({ jsonrpc: "2.0", id: 24, result: { stopReason: "end_turn" } });
  const reply = client.find((message) => message.id === 24);
  assert.equal(reply?.error?.code, -32603);
  assert.equal(reply?.error?.message, "antigravity_turn_error");
  assert.equal(reply?.error?.data?.errorKind, "provider_auth_failed");
  assert.equal(
    reply?.error?.data?.message,
    "Antigravity backend error (UNAUTHENTICATED, HTTP 401).",
  );
  assert.equal(reply?.error?.data?.cowboy?.antigravity_backend?.class, "ok");
  assert.equal(reply?.error?.data?.cowboy?.antigravity_step_failure, undefined);
});

test("unknown model key catalog miss fails as non-recoverable provider_model_not_found without retrying in the stale worker", async () => {
  const logModelMissing = [
    "E1202 05:50:17.047414 44330 errorreport.go:282] agent executor error: generating and executing: unknown model key MODEL_PLACEHOLDER_M532: model not found",
    "E1202 05:50:17.051552 44330 errorreport.go:282] generating and executing: unknown model key MODEL_PLACEHOLDER_M532: model not found",
  ].join("\n");
  const { proxy, agent, client } = harness({
    stepRetryDelaysMs: [0, 0],
    backend: classify(parseRecords(logModelMissing)),
  });
  await openedSession(proxy);
  await proxy.fromClient(
    request(25, "session/prompt", { sessionId: "s", prompt: [{ type: "text", text: "go" }] }),
  );
  await proxy.fromAgent({ jsonrpc: "2.0", id: 25, result: { stopReason: "end_turn" } });
  const prompts = agent.filter((message) => message.method === "session/prompt");
  assert.equal(
    prompts.length,
    1,
    "stale model catalog must never auto-retry in the same agy worker",
  );
  const reply = client.find((message) => message.id === 25);
  assert.equal(reply?.error?.code, -32603);
  assert.equal(reply?.error?.message, "antigravity_turn_error");
  assert.equal(reply?.error?.data?.errorKind, "provider_model_not_found");
  assert.equal(
    reply?.error?.data?.message,
    "Antigravity lost the selected model from its local catalog (MODEL_NOT_FOUND). Send a message to restart and continue.",
  );
  assert.equal(reply?.error?.data?.cowboy?.antigravity_backend?.class, "ok");
  assert.equal(reply?.error?.data?.cowboy?.antigravity_step_failure, undefined);

  // Attempt 1 hits 404 (auto-continues once), attempt 2 hits MODEL_NOT_FOUND -> fails immediately
  // without retrying attempt 2, preserving attempt 1 backend counts.
  const log404 = [
    "I1202 05:17:44.000000 100 http_helpers.go:787] URL: https://daily-cloudcode-pa.googleapis.com/v1internal:streamGenerateContent?alt=sse Trace: 0x1 ResponseID: R1",
    "E1202 05:17:44.577702 100 errorreport.go:282] agent executor error: generating and executing: transport error (NotFound, HTTP 404): Requested entity was not found.",
  ].join("\n");
  const queue = [classify(parseRecords(log404)), classify(parseRecords(logModelMissing))];
  const mixed = harness({
    stepRetryDelaysMs: [0, 0],
    backend: () => queue.shift(),
  });
  await openedSession(mixed.proxy);
  await mixed.proxy.fromClient(
    request(26, "session/prompt", { sessionId: "s", prompt: [{ type: "text", text: "go" }] }),
  );
  await mixed.proxy.fromAgent({ jsonrpc: "2.0", id: 26, result: { stopReason: "end_turn" } });
  const retryPrompt = mixed.agent.filter((message) => message.method === "session/prompt").at(-1);
  assert.notEqual(retryPrompt?.id, 26);
  await mixed.proxy.fromAgent({
    jsonrpc: "2.0",
    id: retryPrompt.id,
    result: { stopReason: "end_turn" },
  });
  const mixedPrompts = mixed.agent.filter((message) => message.method === "session/prompt");
  assert.equal(mixedPrompts.length, 2, "must not retry after attempt 2 hits MODEL_NOT_FOUND");
  const mixedReply = mixed.client.find((message) => message.id === 26);
  assert.equal(mixedReply?.error?.message, "antigravity_turn_error");
  assert.equal(mixedReply?.error?.data?.errorKind, "provider_model_not_found");
  assert.equal(mixedReply?.error?.data?.cowboy?.antigravity_backend?.successes, 1);

  // Cancelled turn with MODEL_NOT_FOUND respects cancellation rather than failing as turn error.
  const cancelled = harness({
    stepRetryDelaysMs: [0, 0],
    backend: classify(parseRecords(logModelMissing)),
  });
  await openedSession(cancelled.proxy);
  await cancelled.proxy.fromClient(
    request(27, "session/prompt", { sessionId: "s", prompt: [{ type: "text", text: "go" }] }),
  );
  await cancelled.proxy.fromClient({
    jsonrpc: "2.0",
    method: "session/cancel",
    params: { sessionId: "s" },
  });
  await cancelled.proxy.fromAgent({ jsonrpc: "2.0", id: 27, result: { stopReason: "end_turn" } });
  const cancelledReply = cancelled.client.find((message) => message.id === 27);
  assert.equal(cancelledReply?.error, undefined);
  assert.equal(cancelledReply?.result?.stopReason, "cancelled");

  // JSON-RPC error reply alongside anchored MODEL_NOT_FOUND log line also gets provider_model_not_found.
  const rpcErr = harness({
    stepRetryDelaysMs: [0, 0],
    backend: classify(parseRecords(logModelMissing)),
  });
  await openedSession(rpcErr.proxy);
  await rpcErr.proxy.fromClient(
    request(28, "session/prompt", { sessionId: "s", prompt: [{ type: "text", text: "go" }] }),
  );
  await rpcErr.proxy.fromAgent({
    jsonrpc: "2.0",
    id: 28,
    error: { code: -32603, message: "unknown model key MODEL_PLACEHOLDER_M532: model not found" },
  });
  const rpcReply = rpcErr.client.find((message) => message.id === 28);
  assert.equal(rpcReply?.error?.message, "antigravity_turn_error");
  assert.equal(rpcReply?.error?.data?.errorKind, "provider_model_not_found");
});

test("missing plan model (startup empty catalog) fails as non-recoverable provider_model_not_found and recycles the worker", async () => {
  const logMissingPlan = [
    "W1219 12:58:04.476000 1495577 user_prompt_submit.go:45] Not running UserPromptSubmit hooks: failed to resolve cascade config: plan model not specified; you must specify a valid model",
    "E1219 12:58:04.480100 1495577 errorreport.go:271] failed to construct executor: plan model not specified; you must specify a valid model",
    "E1219 12:58:04.480200 1495577 errorreport.go:271] plan model not specified; you must specify a valid model",
  ].join("\n");
  let recycled = 0;
  const { proxy, agent, client } = harness({
    stepRetryDelaysMs: [0, 0],
    backend: classify(parseRecords(logMissingPlan)),
    recycle: () => {
      recycled += 1;
    },
  });
  await proxy.fromClient(
    request(9001, "initialize", {
      protocolVersion: 1,
      clientCapabilities: {
        session: { compaction: {}, notices: {} },
        _meta: { [CLEAN_RECYCLE_CAPABILITY_KEY]: { v: 1 } },
      },
    }),
  );
  await proxy.fromAgent({ jsonrpc: "2.0", id: 9001, result: { protocolVersion: 1 } });
  await proxy.fromClient(request(9002, "session/new", { cwd: "/work/repo", mcpServers: [] }));
  await proxy.fromAgent({ jsonrpc: "2.0", id: 9002, result: { sessionId: "s" } });
  await proxy.fromClient(
    request(29, "session/prompt", { sessionId: "s", prompt: [{ type: "text", text: "go" }] }),
  );
  await proxy.fromAgent({
    jsonrpc: "2.0",
    method: "session/update",
    params: {
      sessionId: "s",
      update: {
        sessionUpdate: "agent_message_chunk",
        content: {
          type: "text",
          text: "\n\u26a0 failed to construct executor: plan model not specified; you must specify a valid model\n",
        },
      },
    },
  });
  await proxy.fromAgent({ jsonrpc: "2.0", id: 29, result: { stopReason: "end_turn" } });

  const prompts = agent.filter((message) => message.method === "session/prompt");
  assert.equal(prompts.length, 1, "missing plan model must never auto-retry in the broken worker");
  const reply = client.find((message) => message.id === 29);
  assert.equal(reply?.error?.code, -32603);
  assert.equal(reply?.error?.message, "antigravity_turn_error");
  assert.equal(reply?.error?.data?.errorKind, "provider_model_not_found");
  assert.equal(
    reply?.error?.data?.message,
    "Antigravity started without a loaded model catalog (MODEL_NOT_FOUND). Send a message to restart and continue.",
  );
  assert.equal(reply?.error?.data?.cowboy?.antigravity_backend?.class, "ok");
  assert.equal(reply?.error?.data?.cowboy?.antigravity_step_failure, undefined);
  assert.equal(reply?.error?.data?.cowboy?.recycle_worker, true);
  assert.equal(recycled, 1, "missing plan model must recycle the poisoned agy worker");
  assert.equal(proxy.staleModelCatalog, true);
  assert.equal(proxy.staleCatalogGlobal, true);

  // Any subsequent prompt racing in before process exit is refused with the same errorKind.
  await proxy.fromClient(
    request(30, "session/prompt", { sessionId: "s", prompt: [{ type: "text", text: "again" }] }),
  );
  const blocked = client.find((message) => message.id === 30);
  assert.equal(blocked?.error?.message, "antigravity_turn_error");
  assert.equal(blocked?.error?.data?.errorKind, "provider_model_not_found");
  assert.equal(
    blocked?.error?.data?.message,
    "Antigravity started without a loaded model catalog (MODEL_NOT_FOUND). Send a message to restart and continue.",
  );
});

test("step auto-continue review hardening: truncated observation, backoff refusal, Stop after retry, shutdown during backoff, error usage, recycle, and echo precision", async () => {
  const log404 = [
    "I1202 05:17:44.000000 100 http_helpers.go:787] URL: https://daily-cloudcode-pa.googleapis.com/v1internal:streamGenerateContent?alt=sse Trace: 0x1 ResponseID: R1",
    "E1202 05:17:44.577702 100 errorreport.go:282] agent executor error: generating and executing: transport error (NotFound, HTTP 404): Requested entity was not found.",
  ].join("\n");
  const log429 =
    "E1202 05:17:45.000000 100 errorreport.go:282] agent executor error: generating and executing: transport error (ResourceExhausted, HTTP 429): quota exceeded";
  const logOk =
    "I1202 05:17:46.000000 100 http_helpers.go:787] URL: https://daily-cloudcode-pa.googleapis.com/v1internal:streamGenerateContent?alt=sse Trace: 0x2 ResponseID: R2";

  // 1. Truncated/incomplete evidence observation must NOT authorize automatic continuation.
  const truncated = harness({
    backend: markIncompleteObservation(classify(parseRecords(log404))),
    stepRetryDelaysMs: [0, 0],
  });
  await openedSession(truncated.proxy);
  await truncated.proxy.fromClient(
    request(71, "session/prompt", { sessionId: "s", prompt: [{ type: "text", text: "go" }] }),
  );
  await truncated.proxy.fromAgent({ jsonrpc: "2.0", id: 71, result: { stopReason: "end_turn" } });
  assert.equal(
    truncated.agent.filter((m) => String(m.id).startsWith("cowboy-step-retry-")).length,
    0,
    "incomplete observation must not auto-continue",
  );
  assert.equal(
    truncated.client.find((m) => m.id === 71)?.error?.message,
    `${STEP_FAILED_PREFIX}not_found_404`,
  );

  // 2. Refusal written during backoff between cursors aborts retry and surfaces refusal.
  const first404 = markSettledEndOffset(classify(parseRecords(log404)), 512);
  const gap429 = markSettledEndOffset(classify(parseRecords(log429)), 700);
  const gapRun = harness({
    backend: (call, { cursor }) => {
      if (call === 0) return first404;
      assert.equal(cursor, 512, "gap inspection must start at exact settled end offset");
      return gap429;
    },
    stepRetryDelaysMs: [0],
  });
  await openedSession(gapRun.proxy);
  await gapRun.proxy.fromClient(
    request(72, "session/prompt", { sessionId: "s", prompt: [{ type: "text", text: "go" }] }),
  );
  await gapRun.proxy.fromAgent({ jsonrpc: "2.0", id: 72, result: { stopReason: "end_turn" } });
  assert.equal(
    gapRun.agent.filter((m) => String(m.id).startsWith("cowboy-step-retry-")).length,
    0,
    "refusal written during backoff must stop retry dispatch",
  );
  assert.equal(
    gapRun.client.find((m) => m.id === 72)?.error?.message,
    `${REFUSAL_PREFIX}rate_limited`,
  );

  // 3. Stop arriving AFTER retry dispatch suppresses clean end_turn and structured final answer.
  const stopAfter = harness({
    backend: (call) =>
      call === 0 ? classify(parseRecords(log404)) : classify(parseRecords(logOk)),
    managed: true,
    stepRetryDelaysMs: [0],
  });
  await openedSession(stopAfter.proxy);
  await stopAfter.proxy.fromClient(structuredTurn(73));
  await stopAfter.proxy.fromAgent({ jsonrpc: "2.0", id: 73, result: { stopReason: "end_turn" } });
  const stopRetry = stopAfter.agent.find((m) => String(m.id).startsWith("cowboy-step-retry-"));
  assert.ok(stopRetry);
  const nonce = /matrix-nonce: ([a-f0-9-]{36})/.exec(stopRetry.params.prompt[0].text)[1];
  const validJson = '{"review_complete":true,"verdict":"approve","findings":[]}';
  await stopAfter.proxy.fromClient({
    jsonrpc: "2.0",
    method: "session/cancel",
    params: { sessionId: "s" },
  });
  await stopAfter.proxy.fromAgent(
    agentText(`matrix-nonce: ${nonce}\n${validJson}`, "m-after-stop"),
  );
  await stopAfter.proxy.fromAgent({
    jsonrpc: "2.0",
    id: stopRetry.id,
    result: { stopReason: "end_turn" },
  });
  const stopReply = stopAfter.client.find((m) => m.id === 73);
  assert.equal(stopReply?.error, undefined);
  assert.equal(stopReply?.result?.stopReason, "cancelled");
  assert.equal(
    stopAfter.client.some(
      (m) =>
        m.params?.update?.sessionUpdate === "agent_message_chunk" &&
        m.params?.update?.content?.text === validJson,
    ),
    false,
    "cancelled recovered structured turn must not publish final JSON",
  );

  // 4. Worker exit (beginShutdown) during retry backoff must NOT advertise live-worker antigravity_step_failed.
  const exiting = harness({
    backend: classify(parseRecords(log404)),
    stepRetryDelaysMs: [5000],
  });
  await openedSession(exiting.proxy);
  await exiting.proxy.fromClient(
    request(74, "session/prompt", { sessionId: "s", prompt: [{ type: "text", text: "go" }] }),
  );
  const replyPromise = exiting.proxy.fromAgent({
    jsonrpc: "2.0",
    id: 74,
    result: {
      stopReason: "end_turn",
      usage: { totalTokens: 30, inputTokens: 20, outputTokens: 10 },
    },
  });
  await new Promise((done) => setTimeout(done, 15));
  exiting.proxy.beginShutdown();
  await replyPromise;
  const exitReply = exiting.client.find((m) => m.id === 74);
  assert.equal(exitReply?.error?.message, "antigravity_turn_error");
  assert.equal(exitReply?.error?.data?.errorKind, undefined);
  assert.deepEqual(exitReply?.error?.data?.cowboy?.turn_usage, {
    totalTokens: 30,
    inputTokens: 20,
    outputTokens: 10,
  });

  // 5. Exhausting retries carries reconciled multi-attempt usage on error.data.cowboy.turn_usage.
  const usageRun = harness({
    backend: () => classify(parseRecords(log404)),
    stepRetryDelaysMs: [0],
  });
  await openedSession(usageRun.proxy);
  await usageRun.proxy.fromClient(
    request(75, "session/prompt", { sessionId: "s", prompt: [{ type: "text", text: "go" }] }),
  );
  await usageRun.proxy.fromAgent({
    jsonrpc: "2.0",
    id: 75,
    result: {
      stopReason: "end_turn",
      usage: { totalTokens: 100, inputTokens: 80, outputTokens: 20, cachedReadTokens: 30 },
    },
  });
  const usageRetry = usageRun.agent.find((m) => String(m.id).startsWith("cowboy-step-retry-"));
  await usageRun.proxy.fromAgent({
    jsonrpc: "2.0",
    id: usageRetry.id,
    result: {
      stopReason: "end_turn",
      usage: { totalTokens: 50, inputTokens: 40, outputTokens: 10, cachedReadTokens: 20 },
    },
  });
  const usageReply = usageRun.client.find((m) => m.id === 75);
  assert.equal(usageReply?.error?.message, `${STEP_FAILED_PREFIX}not_found_404`);
  assert.deepEqual(usageReply?.error?.data?.cowboy?.turn_usage, {
    totalTokens: 150,
    inputTokens: 120,
    outputTokens: 30,
    cachedReadTokens: 50,
  });

  // 6. Stale catalog latched during turn recycles worker at turn boundary when cleanRecycle is negotiated, and blocks racing prompts.
  let recycled = 0;
  const stale = harness({
    backend: classify(parseRecords(logOk)),
    recycle: () => {
      recycled += 1;
    },
  });
  await stale.proxy.fromClient(
    request(750, "initialize", {
      protocolVersion: 1,
      clientCapabilities: {
        session: { compaction: {}, notices: {} },
        _meta: { [CLEAN_RECYCLE_CAPABILITY_KEY]: { v: 1 } },
      },
    }),
  );
  await stale.proxy.fromAgent({ jsonrpc: "2.0", id: 750, result: { protocolVersion: 1 } });
  await stale.proxy.fromClient(request(751, "session/new", { cwd: "/work/repo", mcpServers: [] }));
  await stale.proxy.fromAgent({ jsonrpc: "2.0", id: 751, result: { sessionId: "s" } });
  await stale.proxy.fromClient(
    request(76, "session/prompt", { sessionId: "s", prompt: [{ type: "text", text: "go" }] }),
  );
  stale.proxy.markModelCatalogStale("MODEL_PLACEHOLDER_M532", "gemini-4-neon");
  await stale.proxy.fromAgent({ jsonrpc: "2.0", id: 76, result: { stopReason: "end_turn" } });
  const staleReply = stale.client.find((m) => m.id === 76);
  assert.equal(staleReply?.result?.stopReason, "end_turn");
  assert.equal(staleReply?.result?._meta?.cowboy?.recycle_worker, true);
  assert.equal(recycled, 1, "stale catalog must trigger clean recycle at turn boundary");
  await stale.proxy.fromClient(
    request(77, "session/prompt", { sessionId: "s", prompt: [{ type: "text", text: "next" }] }),
  );
  const blockedReply = stale.client.find((m) => m.id === 77);
  assert.equal(blockedReply?.error?.message, "antigravity_turn_error");
  assert.equal(blockedReply?.error?.data?.errorKind, "provider_model_not_found");

  // 7. Genuine user message starting with <matrix_step_recovery> is NEVER dropped on live turn or load.
  const echoTest = harness({ backend: classify(parseRecords(logOk)) });
  await openedSession(echoTest.proxy);
  await echoTest.proxy.fromClient(
    request(78, "session/prompt", {
      sessionId: "s",
      prompt: [{ type: "text", text: `${STEP_RECOVERY_OPEN} user bug report` }],
    }),
  );
  await echoTest.proxy.fromAgent({
    jsonrpc: "2.0",
    method: "session/update",
    params: {
      sessionId: "s",
      update: {
        sessionUpdate: "user_message_chunk",
        content: { type: "text", text: `${STEP_RECOVERY_OPEN} user bug report` },
      },
    },
  });
  assert.ok(
    echoTest.client.some(
      (m) =>
        m.params?.update?.sessionUpdate === "user_message_chunk" &&
        m.params?.update?.content?.text === `${STEP_RECOVERY_OPEN} user bug report`,
    ),
    "genuine user message quoting recovery tag must not be suppressed",
  );
});

test("R2 proxy hardening: gap refusal survives Stop, stale backoff avoids live continue, late catalog fence blocks dispatch, mismatched warning fails turn, partial usage is separated, unknown status is non-auth, and replay requires persisted provenance", async () => {
  const log404 =
    "E1202 05:17:44.577644 43281 errorreport.go:282] agent executor error: generating and executing: transport error (NotFound, HTTP 404): Requested entity was not found.";
  const log429 =
    "E1202 05:17:45.000000 43281 errorreport.go:282] agent executor error: generating and executing: transport error (ResourceExhausted, HTTP 429): quota exceeded";
  const logModelMissing =
    "E1202 05:50:17.047414 44330 errorreport.go:282] agent executor error: generating and executing: unknown model key MODEL_PLACEHOLDER_M532: model not found";
  const log404ThenUnknown = `${log404}\nE1202 05:17:46.000000 43281 errorreport.go:282] agent executor error: generating and executing: transport error (OtherFailure): vendor error`;
  const logOk =
    "I1202 05:18:00.000000 43281 http_helpers.go:787] URL: https://daily-cloudcode-pa.googleapis.com/v1internal:streamGenerateContent?alt=sse Trace: 0x3 ResponseID: R3";

  // 1. Finding #5: Stop arriving while post-backoff gap read is pending MUST NOT drop a proven refusal from gap.
  let releaseGap;
  const gapStop = harness({
    stepRetryDelaysMs: [0],
    backend: async (call, { cursor }) => {
      if (call === 0) return markSettledEndOffset(classify(parseRecords(log404)), 200);
      assert.equal(cursor, 200);
      await new Promise((resolve) => {
        releaseGap = resolve;
      });
      return markSettledEndOffset(classify(parseRecords(log429)), 400);
    },
  });
  await openedSession(gapStop.proxy);
  await gapStop.proxy.fromClient(
    request(81, "session/prompt", { sessionId: "s", prompt: [{ type: "text", text: "go" }] }),
  );
  const replyPromise = gapStop.proxy.fromAgent({
    jsonrpc: "2.0",
    id: 81,
    result: { stopReason: "end_turn" },
  });
  while (!releaseGap) await new Promise((r) => setTimeout(r, 5));
  await gapStop.proxy.fromClient({
    jsonrpc: "2.0",
    method: "session/cancel",
    params: { sessionId: "s" },
  });
  releaseGap();
  await replyPromise;
  const gapStopReply = gapStop.client.find((m) => m.id === 81);
  assert.equal(
    gapStopReply?.error?.message,
    `${REFUSAL_PREFIX}rate_limited`,
    "Stop during backoff gap read must preserve proven account refusal",
  );
  assert.equal(
    gapStop.agent.filter((m) => m.method === "session/prompt").length,
    1,
    "cancelled turn must not dispatch retry",
  );

  // 2. Finding #6: Catalog miss discovered during retry backoff turns the 404 into non-recoverable provider_model_not_found (never live antigravity_step_failed).
  const staleBackoff = harness({
    stepRetryDelaysMs: [0],
    backend: (call) => {
      if (call === 0) return markSettledEndOffset(classify(parseRecords(log404)), 200);
      return markSettledEndOffset(classify(parseRecords(logModelMissing)), 400);
    },
  });
  await openedSession(staleBackoff.proxy);
  await staleBackoff.proxy.fromClient(
    request(82, "session/prompt", { sessionId: "s", prompt: [{ type: "text", text: "go" }] }),
  );
  await staleBackoff.proxy.fromAgent({
    jsonrpc: "2.0",
    id: 82,
    result: { stopReason: "end_turn" },
  });
  const staleBackoffReply = staleBackoff.client.find((m) => m.id === 82);
  assert.equal(staleBackoffReply?.error?.message, "antigravity_turn_error");
  assert.equal(staleBackoffReply?.error?.data?.errorKind, "provider_model_not_found");
  assert.equal(staleBackoff.proxy.staleModelCatalog, true);

  // 3. Finding #7: Stale catalog latched while prompt awaits evidence.mark() refuses at synchronous promotion without dispatching to agy.
  let releaseMark;
  const lateFence = harness({
    backend: classify(parseRecords(logOk)),
    mark: () =>
      new Promise((resolve) => {
        releaseMark = () => resolve(42);
      }),
  });
  await openedSession(lateFence.proxy);
  const pendingPrompt = lateFence.proxy.fromClient(
    request(83, "session/prompt", { sessionId: "s", prompt: [{ type: "text", text: "late" }] }),
  );
  while (!releaseMark) await new Promise((r) => setTimeout(r, 5));
  lateFence.proxy.markModelCatalogStale("MODEL_PLACEHOLDER_M532");
  releaseMark();
  await pendingPrompt;
  const lateFenceReply = lateFence.client.find((m) => m.id === 83);
  assert.equal(lateFenceReply?.error?.message, "antigravity_turn_error");
  assert.equal(lateFenceReply?.error?.data?.errorKind, "provider_model_not_found");
  assert.equal(
    lateFence.agent.filter((m) => m.method === "session/prompt").length,
    0,
    "prompt must never dispatch once catalog goes stale during async prep",
  );
  assert.equal(lateFence.proxy.reservedTurns.size, 0, "reservation must be released");

  // 4. Finding #8 & #9: Owner with concurrent subagent and mismatched warning declines retry and fails with generic turn error (never silent end_turn success).
  const mismatched = harness({
    stepRetryDelaysMs: [0],
    backend: classify(parseRecords(log404)),
  });
  await openedSession(mismatched.proxy);
  await mismatched.proxy.fromClient(
    request(84, "session/prompt", { sessionId: "s", prompt: [{ type: "text", text: "go" }] }),
  );
  mismatched.proxy.turns.get("s").subagents = true;
  await mismatched.proxy.fromAgent({
    jsonrpc: "2.0",
    method: "session/update",
    params: {
      sessionId: "s",
      update: {
        sessionUpdate: "agent_message_chunk",
        content: { type: "text", text: "\n\u26a0 INTERNAL (code 500): Internal error.\n" },
      },
    },
  });
  await mismatched.proxy.fromAgent({
    jsonrpc: "2.0",
    id: 84,
    result: { stopReason: "end_turn" },
  });
  assert.equal(
    mismatched.agent.filter((m) => m.method === "session/prompt").length,
    1,
    "concurrent subagent turn must decline auto-retry",
  );
  const mismatchedReply = mismatched.client.find((m) => m.id === 84);
  assert.equal(mismatchedReply?.error?.message, "antigravity_turn_error");
  assert.equal(
    mismatchedReply?.error?.data?.errorKind,
    undefined,
    "mismatched warning must not fabricate an uncorroborated errorKind",
  );

  // 5. Finding #12: Failed recovery attempt without usage (JSON-RPC error or forced mid-retry exit) publishes partial_turn_usage instead of whole-turn turn_usage.
  const partialErr = harness({
    stepRetryDelaysMs: [0],
    backend: (call) =>
      call === 0
        ? classify(parseRecords(log404))
        : {
            class: "ok",
            successes: 0,
            barrier: false,
            prompts: 1,
            dispatches: 1,
            transient: 0,
            refusals: [],
          },
  });
  await openedSession(partialErr.proxy);
  await partialErr.proxy.fromClient(
    request(85, "session/prompt", { sessionId: "s", prompt: [{ type: "text", text: "go" }] }),
  );
  await partialErr.proxy.fromAgent({
    jsonrpc: "2.0",
    id: 85,
    result: {
      stopReason: "end_turn",
      usage: { totalTokens: 100, inputTokens: 80, outputTokens: 20 },
    },
  });
  const retry85 = partialErr.agent.find((m) => String(m.id).startsWith("cowboy-step-retry-"));
  await partialErr.proxy.fromAgent({
    jsonrpc: "2.0",
    id: retry85.id,
    error: { code: -32000, message: "stream failed mid-attempt" },
  });
  const partialErrReply = partialErr.client.find((m) => m.id === 85);
  assert.equal(partialErrReply?.error?.data?.cowboy?.turn_usage, undefined);
  assert.deepEqual(partialErrReply?.error?.data?.cowboy?.partial_turn_usage, {
    totalTokens: 100,
    inputTokens: 80,
    outputTokens: 20,
  });

  const partialExit = harness({
    stepRetryDelaysMs: [0],
    backend: classify(parseRecords(log404)),
  });
  await openedSession(partialExit.proxy);
  await partialExit.proxy.fromClient(
    request(86, "session/prompt", { sessionId: "s", prompt: [{ type: "text", text: "go" }] }),
  );
  await partialExit.proxy.fromAgent({
    jsonrpc: "2.0",
    id: 86,
    result: {
      stopReason: "end_turn",
      usage: { totalTokens: 90, inputTokens: 70, outputTokens: 20 },
    },
  });
  assert.ok(partialExit.agent.find((m) => String(m.id).startsWith("cowboy-step-retry-")));
  partialExit.proxy.settleExit({ force: true });
  const partialExitReply = partialExit.client.find((m) => m.id === 86);
  assert.equal(partialExitReply?.error?.data?.cowboy?.turn_usage, undefined);
  assert.deepEqual(partialExitReply?.error?.data?.cowboy?.partial_turn_usage, {
    totalTokens: 90,
    inputTokens: 70,
    outputTokens: 20,
  });

  // 6. Finding #13: Unknown mixed-case statusTransport following a 404 blocks auto-retry and emits generic turn error (NOT provider_auth_failed).
  const unknownStatus = harness({
    stepRetryDelaysMs: [0],
    backend: classify(parseRecords(log404ThenUnknown)),
  });
  await openedSession(unknownStatus.proxy);
  await unknownStatus.proxy.fromClient(
    request(87, "session/prompt", { sessionId: "s", prompt: [{ type: "text", text: "go" }] }),
  );
  await unknownStatus.proxy.fromAgent({
    jsonrpc: "2.0",
    id: 87,
    result: { stopReason: "end_turn" },
  });
  assert.equal(unknownStatus.agent.filter((m) => m.method === "session/prompt").length, 1);
  const unknownReply = unknownStatus.client.find((m) => m.id === 87);
  assert.equal(unknownReply?.error?.message, "antigravity_turn_error");
  assert.equal(unknownReply?.error?.data?.errorKind, undefined);

  // 7. Finding #14: Replay never hides a user-pasted recovery template unless Cowboy injected it, and suppresses genuine injected blocks across restarts via persisted ledger.
  const stateDir = mkdtempSync(join(tmpdir(), "cowboy-recovery-ledger-"));
  try {
    const pasted = stepRecoveryBlock({ status: "NOT_FOUND", code: 404 }).text;
    const cleanSession = harness({
      backend: classify(parseRecords(logOk)),
      recoveryStateDir: stateDir,
    });
    await openedSession(cleanSession.proxy);
    await cleanSession.proxy.fromAgent({
      jsonrpc: "2.0",
      method: "session/update",
      params: {
        sessionId: "s",
        update: {
          sessionUpdate: "user_message_chunk",
          content: { type: "text", text: pasted },
        },
      },
    });
    assert.ok(
      cleanSession.client.some(
        (m) =>
          m.params?.update?.sessionUpdate === "user_message_chunk" &&
          m.params?.update?.content?.text === pasted,
      ),
      "pasted recovery template in a session where Cowboy never injected it must remain visible on replay",
    );

    // Now inject a real recovery prompt in proxy 1, then replay in a fresh proxy 2 sharing stateDir.
    let retryCall = 0;
    const injector = harness({
      stepRetryDelaysMs: [0],
      recoveryStateDir: stateDir,
      backend: () =>
        retryCall++ === 0 ? classify(parseRecords(log404)) : classify(parseRecords(logOk)),
    });
    await openedSession(injector.proxy);
    await injector.proxy.fromClient(
      request(88, "session/prompt", { sessionId: "s", prompt: [{ type: "text", text: "work" }] }),
    );
    await injector.proxy.fromAgent({
      jsonrpc: "2.0",
      id: 88,
      result: { stopReason: "end_turn" },
    });
    const injectedPrompt = injector.agent.find((m) =>
      String(m.id).startsWith("cowboy-step-retry-"),
    );
    const injectedText = injectedPrompt.params.prompt[0].text;
    await injector.proxy.fromAgent({
      jsonrpc: "2.0",
      id: injectedPrompt.id,
      result: { stopReason: "end_turn" },
    });

    const restarted = harness({
      backend: classify(parseRecords(logOk)),
      recoveryStateDir: stateDir,
    });
    await openedSession(restarted.proxy);
    await restarted.proxy.fromAgent({
      jsonrpc: "2.0",
      method: "session/update",
      params: {
        sessionId: "s",
        update: {
          sessionUpdate: "user_message_chunk",
          content: { type: "text", text: injectedText },
        },
      },
    });
    assert.equal(
      restarted.client.some((m) => m.params?.update?.sessionUpdate === "user_message_chunk"),
      false,
      "genuinely injected recovery block must remain suppressed during session/load replay across restarts",
    );
    await restarted.proxy.fromAgent({
      jsonrpc: "2.0",
      method: "session/update",
      params: {
        sessionId: "s",
        update: {
          sessionUpdate: "user_message_chunk",
          content: { type: "text", text: pasted },
        },
      },
    });
    assert.ok(
      restarted.client.some(
        (m) =>
          m.params?.update?.sessionUpdate === "user_message_chunk" &&
          m.params?.update?.content?.text === pasted,
      ),
      "uninjected pasted template must remain visible even in a session that had a different injected recovery block",
    );
  } finally {
    rmSync(stateDir, { recursive: true, force: true });
  }
});

test("R3 proxy hardening: Stop-during-backoff refusal, gap terminal/progress folding, concurrent root isolation, correction gap fence, catalog+refusal lifecycle, immediate catalog latch, last-reply recycle, initialize negotiation, owner warning truncation, pre-dispatch usage proof, and replay count budget", async () => {
  const log404 =
    "E1202 05:17:44.577644 43281 errorreport.go:282] agent executor error: generating and executing: transport error (NotFound, HTTP 404): Requested entity was not found.";
  const log429 =
    "E1202 05:17:45.000000 43281 errorreport.go:282] agent executor error: generating and executing: transport error (ResourceExhausted, HTTP 429): quota exceeded";
  const log401 =
    "E1202 05:17:45.500000 43281 errorreport.go:282] agent executor error: generating and executing: transport error (Unauthenticated, HTTP 401): invalid credentials";
  const logCancelled =
    "E1202 05:17:45.600000 43281 errorreport.go:282] agent executor error: generating and executing: transport error (Canceled, HTTP 499): context canceled";
  const logModelMissing =
    "E1202 05:50:17.047414 44330 errorreport.go:282] agent executor error: generating and executing: unknown model key MODEL_PLACEHOLDER_M532: model not found";
  const logOk =
    "I1202 05:18:00.000000 43281 http_helpers.go:787] URL: https://daily-cloudcode-pa.googleapis.com/v1internal:streamGenerateContent?alt=sse Trace: 0x3 ResponseID: R3";
  const openRoot = async (h, sessionId, reqId) => {
    await h.proxy.fromClient(request(reqId, "session/new", { cwd: "/work/repo", mcpServers: [] }));
    await h.proxy.fromAgent({ jsonrpc: "2.0", id: reqId, result: { sessionId } });
  };
  const negotiateRecycle = async (h, initId = 900) => {
    await h.proxy.fromClient(
      request(initId, "initialize", {
        protocolVersion: 1,
        clientCapabilities: { session: { compaction: {}, notices: {} } },
        _meta: { [CLEAN_RECYCLE_CAPABILITY_KEY]: { v: 1 } },
      }),
    );
    await h.proxy.fromAgent({ jsonrpc: "2.0", id: initId, result: { protocolVersion: 1 } });
  };

  // 1. R3-#4: Stop waking the backoff timer MUST still settle intervening gap bytes and surface a refusal logged after first settle.
  const stopBackoff = harness({
    stepRetryDelaysMs: [500],
    backend: (call, { cursor }) => {
      if (call === 0) return markSettledEndOffset(classify(parseRecords(log404)), 100);
      assert.equal(cursor, 100, "Stop wakeup must still inspect intervening gap bytes");
      return markSettledEndOffset(classify(parseRecords(log429)), 200);
    },
  });
  await openedSession(stopBackoff.proxy);
  await stopBackoff.proxy.fromClient(
    request(901, "session/prompt", { sessionId: "s", prompt: [{ type: "text", text: "go" }] }),
  );
  const stopBackoffTask = stopBackoff.proxy.fromAgent({
    jsonrpc: "2.0",
    id: 901,
    result: { stopReason: "end_turn" },
  });
  await new Promise((r) => setTimeout(r, 20));
  await stopBackoff.proxy.fromClient({
    jsonrpc: "2.0",
    method: "session/cancel",
    params: { sessionId: "s" },
  });
  await stopBackoffTask;
  assert.equal(
    stopBackoff.agent.filter((m) => String(m.id).startsWith("cowboy-step-retry-")).length,
    0,
  );
  assert.equal(
    stopBackoff.client.find((m) => m.id === 901)?.error?.message,
    `${REFUSAL_PREFIX}rate_limited`,
  );

  // 2. R3-#5: Intervening gap with bare HTTP 401, CANCELLED, or backend success vetoes retry and folds outcome in order.
  const gap401 = harness({
    stepRetryDelaysMs: [0],
    backend: (call) =>
      call === 0
        ? markSettledEndOffset(classify(parseRecords(log404)), 100)
        : markSettledEndOffset(classify(parseRecords(log401)), 200),
  });
  await openedSession(gap401.proxy);
  await gap401.proxy.fromClient(
    request(902, "session/prompt", { sessionId: "s", prompt: [{ type: "text", text: "go" }] }),
  );
  await gap401.proxy.fromAgent({
    jsonrpc: "2.0",
    method: "session/update",
    params: {
      sessionId: "s",
      update: {
        sessionUpdate: "agent_message_chunk",
        content: {
          type: "text",
          text: "\n\u26a0 NOT_FOUND (code 404): Requested entity was not found.\n",
        },
      },
    },
  });
  await gap401.proxy.fromAgent({ jsonrpc: "2.0", id: 902, result: { stopReason: "end_turn" } });
  assert.equal(gap401.agent.filter((m) => String(m.id).startsWith("cowboy-step-retry-")).length, 0);
  assert.equal(
    gap401.client.find((m) => m.id === 902)?.error?.data?.errorKind,
    "provider_auth_failed",
  );

  for (const [reqId, gapLog, label] of [
    [903, logCancelled, "native cancellation"],
    [904, logOk, "later backend success"],
  ]) {
    const gapSup = harness({
      stepRetryDelaysMs: [0],
      backend: (call) =>
        call === 0
          ? markSettledEndOffset(classify(parseRecords(log404)), 100)
          : markSettledEndOffset(classify(parseRecords(gapLog)), 200),
    });
    await openedSession(gapSup.proxy);
    await gapSup.proxy.fromClient(
      request(reqId, "session/prompt", { sessionId: "s", prompt: [{ type: "text", text: "go" }] }),
    );
    await gapSup.proxy.fromAgent({ jsonrpc: "2.0", id: reqId, result: { stopReason: "end_turn" } });
    assert.equal(
      gapSup.agent.filter((m) => String(m.id).startsWith("cowboy-step-retry-")).length,
      0,
      `${label} in gap must veto retry`,
    );
    assert.equal(
      gapSup.client.find((m) => m.id === reqId)?.result?.stopReason,
      "end_turn",
      `${label} in gap supersedes earlier 404`,
    );
  }

  // 3. R3-#6: Concurrent root sessions latch attemptConcurrent on each other and decline auto-continue.
  const twoRoots = harness({
    stepRetryDelaysMs: [0],
    backend: (call) =>
      call === 0 ? classify(parseRecords(log404)) : classify(parseRecords(logOk)),
  });
  await twoRoots.proxy.fromClient(request(9, "initialize", { protocolVersion: 1 }));
  await twoRoots.proxy.fromAgent({ jsonrpc: "2.0", id: 9, result: { protocolVersion: 1 } });
  await openRoot(twoRoots, "s1", 10);
  await openRoot(twoRoots, "s2", 11);
  await twoRoots.proxy.fromClient(
    request(905, "session/prompt", { sessionId: "s1", prompt: [{ type: "text", text: "a" }] }),
  );
  await twoRoots.proxy.fromClient(
    request(906, "session/prompt", { sessionId: "s2", prompt: [{ type: "text", text: "b" }] }),
  );
  await twoRoots.proxy.fromAgent({ jsonrpc: "2.0", id: 906, result: { stopReason: "end_turn" } });
  await twoRoots.proxy.fromAgent({ jsonrpc: "2.0", id: 905, result: { stopReason: "end_turn" } });
  assert.equal(
    twoRoots.agent.filter((m) => String(m.id).startsWith("cowboy-step-retry-")).length,
    0,
    "overlapping root sessions must never authorize auto-continue from shared log",
  );

  // 4. R3-#7: Structured correction honors incomplete-evidence fence AND reads contiguous gap before dispatching.
  const corrIncomplete = harness({
    managed: true,
    backend: markIncompleteObservation(classify(parseRecords(logOk))),
  });
  await openedSession(corrIncomplete.proxy);
  await corrIncomplete.proxy.fromClient(structuredTurn(907));
  await corrIncomplete.proxy.fromAgent(agentText("not json", "m-bad-1"));
  await corrIncomplete.proxy.fromAgent({
    jsonrpc: "2.0",
    id: 907,
    result: { stopReason: "end_turn" },
  });
  assert.equal(
    corrIncomplete.agent.filter((m) => String(m.id).startsWith("cowboy-correction-")).length,
    0,
    "incomplete observation must block structured correction dispatch",
  );

  const corrGapRefusal = harness({
    managed: true,
    backend: (call, { cursor }) => {
      if (call === 0) return markSettledEndOffset(classify(parseRecords(logOk)), 300);
      assert.equal(cursor, 300, "correction gap read must start at settled end offset");
      return markSettledEndOffset(classify(parseRecords(log429)), 400);
    },
  });
  await openedSession(corrGapRefusal.proxy);
  await corrGapRefusal.proxy.fromClient(structuredTurn(908));
  await corrGapRefusal.proxy.fromAgent(agentText("not json", "m-bad-2"));
  await corrGapRefusal.proxy.fromAgent({
    jsonrpc: "2.0",
    id: 908,
    result: { stopReason: "end_turn" },
  });
  assert.equal(
    corrGapRefusal.agent.filter((m) => String(m.id).startsWith("cowboy-correction-")).length,
    0,
    "refusal logged in gap must block structured correction dispatch",
  );
  assert.equal(
    corrGapRefusal.client.find((m) => m.id === 908)?.error?.message,
    `${REFUSAL_PREFIX}rate_limited`,
  );

  // 5. R3-#11 & #14: Gap with BOTH refusal and catalog miss latches both and recycles on refusal reply when negotiated; unnegotiated worker never recycles.
  let refusalRecycled = 0;
  const bothSignals = harness({
    stepRetryDelaysMs: [0],
    backend: (call) =>
      call === 0
        ? markSettledEndOffset(classify(parseRecords(log404)), 100)
        : markSettledEndOffset(classify(parseRecords(`${log429}\n${logModelMissing}`)), 200),
    recycle: () => {
      refusalRecycled += 1;
    },
  });
  await negotiateRecycle(bothSignals, 909);
  assert.equal(
    bothSignals.agent[0].params._meta,
    undefined,
    "CLEAN_RECYCLE_CAPABILITY_KEY must be stripped before forwarding initialize to agy",
  );
  await openRoot(bothSignals, "s", 9091);
  await bothSignals.proxy.fromClient(
    request(910, "session/prompt", { sessionId: "s", prompt: [{ type: "text", text: "go" }] }),
  );
  await bothSignals.proxy.fromAgent({
    jsonrpc: "2.0",
    id: 910,
    result: { stopReason: "end_turn" },
  });
  const bothReply = bothSignals.client.find((m) => m.id === 910);
  assert.equal(bothReply?.error?.message, `${REFUSAL_PREFIX}rate_limited`);
  assert.equal(bothReply?.error?.data?.cowboy?.recycle_worker, true);
  assert.equal(bothSignals.proxy.staleModelCatalog, true);
  assert.equal(refusalRecycled, 1);

  let legacyRecycled = 0;
  const legacyWorker = harness({
    backend: classify(parseRecords(logOk)),
    recycle: () => {
      legacyRecycled += 1;
    },
  });
  await openedSession(legacyWorker.proxy);
  await legacyWorker.proxy.fromClient(
    request(911, "session/prompt", { sessionId: "s", prompt: [{ type: "text", text: "go" }] }),
  );
  legacyWorker.proxy.markModelCatalogStale("MODEL_PLACEHOLDER_M532");
  await legacyWorker.proxy.fromAgent({
    jsonrpc: "2.0",
    id: 911,
    result: { stopReason: "end_turn" },
  });
  assert.equal(
    legacyWorker.client.find((m) => m.id === 911)?.result?._meta?.cowboy?.recycle_worker,
    undefined,
  );
  assert.equal(legacyRecycled, 0, "unnegotiated legacy worker must never receive clean recycle");

  // 6. R3-#12: Native JSON-RPC error carrying catalog miss latches staleModelCatalog BEFORE settleMemory awaits.
  let releaseMemory;
  const memFence = harness({
    backend: classify(parseRecords(logModelMissing)),
    memory: {
      recall: async () => undefined,
      add: () => {},
      finish: () =>
        new Promise((resolve) => {
          releaseMemory = resolve;
        }),
    },
  });
  await openedSession(memFence.proxy);
  await memFence.proxy.fromClient(
    request(912, "session/prompt", { sessionId: "s", prompt: [{ type: "text", text: "go" }] }),
  );
  const errTask = memFence.proxy.fromAgent({
    jsonrpc: "2.0",
    id: 912,
    error: { code: -32603, message: "model not found" },
  });
  await new Promise((r) => setTimeout(r, 10));
  assert.equal(
    memFence.proxy.staleModelCatalog,
    true,
    "catalog miss must latch before settleMemory",
  );
  await memFence.proxy.fromClient(
    request(913, "session/prompt", { sessionId: "s", prompt: [{ type: "text", text: "racing" }] }),
  );
  assert.equal(
    memFence.client.find((m) => m.id === 913)?.error?.data?.errorKind,
    "provider_model_not_found",
    "racing prompt during settleMemory must be refused by stale catalog fence",
  );
  releaseMemory?.();
  await errTask;

  // 7. R3-#13: With two concurrent root prompts, recycle_worker and requestRecycle fire ONLY on the last settling reply.
  let lastOnlyRecycled = 0;
  const lastOnly = harness({
    backend: classify(parseRecords(logOk)),
    recycle: () => {
      lastOnlyRecycled += 1;
    },
  });
  await negotiateRecycle(lastOnly, 914);
  await openRoot(lastOnly, "s1", 20);
  await openRoot(lastOnly, "s2", 21);
  await lastOnly.proxy.fromClient(
    request(915, "session/prompt", { sessionId: "s1", prompt: [{ type: "text", text: "a" }] }),
  );
  await lastOnly.proxy.fromClient(
    request(916, "session/prompt", { sessionId: "s2", prompt: [{ type: "text", text: "b" }] }),
  );
  lastOnly.proxy.markModelCatalogStale("MODEL_PLACEHOLDER_M532");
  await lastOnly.proxy.fromAgent({ jsonrpc: "2.0", id: 915, result: { stopReason: "end_turn" } });
  assert.equal(
    lastOnly.client.find((m) => m.id === 915)?.result?._meta?.cowboy?.recycle_worker,
    undefined,
  );
  assert.equal(
    lastOnlyRecycled,
    0,
    "first settling prompt must not recycle while sibling prompt runs",
  );
  await lastOnly.proxy.fromAgent({ jsonrpc: "2.0", id: 916, result: { stopReason: "end_turn" } });
  assert.equal(
    lastOnly.client.find((m) => m.id === 916)?.result?._meta?.cowboy?.recycle_worker,
    true,
  );
  assert.equal(lastOnlyRecycled, 1, "final settling prompt must trigger clean recycle");

  // 8. R3-#16: Owner path parses untruncated warning >160 chars AND fails on unparseable corroborated warning.
  const longKey = `MODEL_PLACEHOLDER_${"Z".repeat(100)}`;
  const logLongMiss = `E1202 05:50:17.047414 44330 errorreport.go:282] agent executor error: generating and executing: unknown model key ${longKey}: model not found`;
  const ownerLong = harness({ backend: classify(parseRecords(logLongMiss)) });
  await openedSession(ownerLong.proxy);
  await ownerLong.proxy.fromClient(
    request(917, "session/prompt", { sessionId: "s", prompt: [{ type: "text", text: "go" }] }),
  );
  ownerLong.proxy.turns.get("s").attemptConcurrent = true;
  await ownerLong.proxy.fromAgent({
    jsonrpc: "2.0",
    method: "session/update",
    params: {
      sessionId: "s",
      update: {
        sessionUpdate: "agent_message_chunk",
        content: {
          type: "text",
          text: `\n\u26a0 agent executor error: generating and executing: unknown model key ${longKey}: model not found\n`,
        },
      },
    },
  });
  await ownerLong.proxy.fromAgent({ jsonrpc: "2.0", id: 917, result: { stopReason: "end_turn" } });
  assert.equal(
    ownerLong.client.find((m) => m.id === 917)?.error?.data?.errorKind,
    "provider_model_not_found",
  );

  const ownerUnparseable = harness({ backend: classify(parseRecords(log404)) });
  await openedSession(ownerUnparseable.proxy);
  await ownerUnparseable.proxy.fromClient(
    request(918, "session/prompt", { sessionId: "s", prompt: [{ type: "text", text: "go" }] }),
  );
  ownerUnparseable.proxy.turns.get("s").attemptConcurrent = true;
  await ownerUnparseable.proxy.fromAgent({
    jsonrpc: "2.0",
    method: "session/update",
    params: {
      sessionId: "s",
      update: {
        sessionUpdate: "agent_message_chunk",
        content: { type: "text", text: "\n\u26a0 Backend stopped unexpectedly.\n" },
      },
    },
  });
  await ownerUnparseable.proxy.fromAgent({
    jsonrpc: "2.0",
    id: 918,
    result: { stopReason: "end_turn" },
  });
  assert.equal(
    ownerUnparseable.client.find((m) => m.id === 918)?.error?.message,
    "antigravity_turn_error",
  );

  // 9. R3-#17: Empty log window (prompts: 0) on RPC error publishes partial_turn_usage; proven pre-dispatch (prompts: 1, dispatches: 0) publishes turn_usage; end_turn missing usage preserves prior attempt under partial_turn_usage.
  const emptyErr = harness({
    stepRetryDelaysMs: [0],
    backend: (call) =>
      call === 0
        ? classify(parseRecords(log404))
        : {
            class: "ok",
            successes: 0,
            barrier: false,
            prompts: 0,
            dispatches: 0,
            transient: 0,
            refusals: [],
          },
  });
  await openedSession(emptyErr.proxy);
  await emptyErr.proxy.fromClient(
    request(919, "session/prompt", { sessionId: "s", prompt: [{ type: "text", text: "go" }] }),
  );
  await emptyErr.proxy.fromAgent({
    jsonrpc: "2.0",
    id: 919,
    result: {
      stopReason: "end_turn",
      usage: { totalTokens: 60, inputTokens: 50, outputTokens: 10 },
    },
  });
  const retry919 = emptyErr.agent.find((m) => String(m.id).startsWith("cowboy-step-retry-"));
  await emptyErr.proxy.fromAgent({
    jsonrpc: "2.0",
    id: retry919.id,
    error: { code: -32603, message: "empty window error" },
  });
  assert.equal(
    emptyErr.client.find((m) => m.id === 919)?.error?.data?.cowboy?.turn_usage,
    undefined,
  );
  assert.deepEqual(
    emptyErr.client.find((m) => m.id === 919)?.error?.data?.cowboy?.partial_turn_usage,
    {
      totalTokens: 60,
      inputTokens: 50,
      outputTokens: 10,
    },
  );

  const provenZeroErr = harness({
    stepRetryDelaysMs: [0],
    backend: (call) =>
      call === 0
        ? classify(parseRecords(log404))
        : {
            class: "ok",
            successes: 0,
            barrier: false,
            prompts: 1,
            dispatches: 0,
            transient: 0,
            refusals: [],
          },
  });
  await openedSession(provenZeroErr.proxy);
  await provenZeroErr.proxy.fromClient(
    request(920, "session/prompt", { sessionId: "s", prompt: [{ type: "text", text: "go" }] }),
  );
  await provenZeroErr.proxy.fromAgent({
    jsonrpc: "2.0",
    id: 920,
    result: {
      stopReason: "end_turn",
      usage: { totalTokens: 60, inputTokens: 50, outputTokens: 10 },
    },
  });
  const retry920 = provenZeroErr.agent.find((m) => String(m.id).startsWith("cowboy-step-retry-"));
  await provenZeroErr.proxy.fromAgent({
    jsonrpc: "2.0",
    id: retry920.id,
    error: { code: -32603, message: "local pre-dispatch error" },
  });
  assert.deepEqual(
    provenZeroErr.client.find((m) => m.id === 920)?.error?.data?.cowboy?.turn_usage,
    {
      totalTokens: 60,
      inputTokens: 50,
      outputTokens: 10,
    },
  );

  const endTurnMissingUsage = harness({
    stepRetryDelaysMs: [0],
    backend: (call) =>
      call === 0 ? classify(parseRecords(log404)) : classify(parseRecords(logOk)),
  });
  await openedSession(endTurnMissingUsage.proxy);
  await endTurnMissingUsage.proxy.fromClient(
    request(921, "session/prompt", { sessionId: "s", prompt: [{ type: "text", text: "go" }] }),
  );
  await endTurnMissingUsage.proxy.fromAgent({
    jsonrpc: "2.0",
    id: 921,
    result: {
      stopReason: "end_turn",
      usage: { totalTokens: 80, inputTokens: 60, outputTokens: 20 },
    },
  });
  const retry921 = endTurnMissingUsage.agent.find((m) =>
    String(m.id).startsWith("cowboy-step-retry-"),
  );
  await endTurnMissingUsage.proxy.fromAgent({
    jsonrpc: "2.0",
    id: retry921.id,
    result: { stopReason: "end_turn" },
  });
  const missUsageReply = endTurnMissingUsage.client.find((m) => m.id === 921);
  assert.equal(missUsageReply?.result?.usage, undefined);
  assert.equal(missUsageReply?.result?._meta?.cowboy?.turn_usage, undefined);
  assert.deepEqual(missUsageReply?.result?._meta?.cowboy?.partial_turn_usage, {
    totalTokens: 80,
    inputTokens: 60,
    outputTokens: 20,
  });

  // 10. R3-#20: Per-replay occurrence count suppresses only the recorded number of injected blocks, preserving an identical later user paste.
  const countDir = mkdtempSync(join(tmpdir(), "cowboy-recovery-count-"));
  try {
    let callIdx = 0;
    const inj = harness({
      stepRetryDelaysMs: [0],
      recoveryStateDir: countDir,
      backend: () =>
        callIdx++ === 0 ? classify(parseRecords(log404)) : classify(parseRecords(logOk)),
    });
    await openedSession(inj.proxy);
    await inj.proxy.fromClient(
      request(922, "session/prompt", { sessionId: "s", prompt: [{ type: "text", text: "go" }] }),
    );
    await inj.proxy.fromAgent({ jsonrpc: "2.0", id: 922, result: { stopReason: "end_turn" } });
    const injected = inj.agent.find((m) => String(m.id).startsWith("cowboy-step-retry-"));
    const exactText = injected.params.prompt[0].text;
    await inj.proxy.fromAgent({
      jsonrpc: "2.0",
      id: injected.id,
      result: { stopReason: "end_turn" },
    });

    const replay = harness({
      backend: classify(parseRecords(logOk)),
      recoveryStateDir: countDir,
    });
    await openedSession(replay.proxy);
    const replayUpdate = {
      jsonrpc: "2.0",
      method: "session/update",
      params: {
        sessionId: "s",
        update: { sessionUpdate: "user_message_chunk", content: { type: "text", text: exactText } },
      },
    };
    await replay.proxy.fromAgent(replayUpdate);
    await replay.proxy.fromAgent(replayUpdate);
    const visibleCopies = replay.client.filter(
      (m) =>
        m.params?.update?.sessionUpdate === "user_message_chunk" &&
        m.params?.update?.content?.text === exactText,
    );
    assert.equal(
      visibleCopies.length,
      1,
      "first occurrence consumed by persisted budget; identical second copy pasted by user remains visible",
    );
  } finally {
    rmSync(countDir, { recursive: true, force: true });
  }
});

test("R4 proxy hardening: reservation across capability sync, cursor overlap, ordered gap folding, warning retirement, unparseable warning, RPC recycle quiescence, and scoped replay budgets", async () => {
  const log404 =
    "E1201 14:15:17.817513 24675 errorreport.go:282] agent executor error: generating and executing: transport error (NotFound, HTTP 404): Requested entity was not found.";
  const log401 =
    "E1201 14:16:01.000000 24675 errorreport.go:282] agent executor error: generating and executing: transport error (Unauthenticated, HTTP 401): invalid credentials";
  const logOk =
    "I1201 14:16:00.000000 24675 http_helpers.go:787] URL: https://daily-cloudcode-pa.googleapis.com/v1internal:streamGenerateContent?alt=sse Trace: 0x2 ResponseID: R2";
  const logMiss =
    "E1202 05:50:17.047414 44330 errorreport.go:282] agent executor error: generating and executing: unknown model key MODEL_R4_GAP: model not found";
  const logReq401 = [
    "E1202 05:50:18.000000 44330 http_helpers.go:412] Failed to make code assist backend request (https://daily-cloudcode-pa.googleapis.com/v1internal:streamGenerateContent?alt=sse): {",
    '  "error": { "code": 401, "status": "UNAUTHENTICATED" }',
    "}",
  ].join("\n");

  // 1. R4-#9: Stop or stale catalog latching during capability sync settles prompt cleanly without native dispatch.
  let releaseSync1;
  const syncGate1 = new Promise((resolve) => {
    releaseSync1 = resolve;
  });
  const capStop = harness({ backend: classify(parseRecords(logOk)) });
  await openedSession(capStop.proxy);
  const rt1 = await capStop.proxy.runtime;
  rt1.facade.extensions = { needsCapabilitySync: () => true };
  rt1.facade.syncCapabilities = async () => {
    await syncGate1;
    return false;
  };
  const promptPromise1 = capStop.proxy.fromClient(
    request(1001, "session/prompt", { sessionId: "s", prompt: [{ type: "text", text: "hi" }] }),
  );
  await new Promise((r) => setTimeout(r, 15));
  await capStop.proxy.fromClient({
    jsonrpc: "2.0",
    method: "session/cancel",
    params: { sessionId: "s" },
  });
  releaseSync1();
  await promptPromise1;
  assert.equal(
    capStop.agent.some((m) => m.method === "session/prompt"),
    false,
    "cancelled prompt during capability sync must never write to agy",
  );
  assert.equal(
    capStop.client.find((m) => m.id === 1001)?.result?.stopReason,
    "cancelled",
    "cancelled prompt during capability sync must still answer the original request",
  );

  let releaseSync2;
  const syncGate2 = new Promise((resolve) => {
    releaseSync2 = resolve;
  });
  const capStale = harness({ backend: classify(parseRecords(logOk)) });
  await openedSession(capStale.proxy);
  const rt2 = await capStale.proxy.runtime;
  rt2.facade.extensions = { needsCapabilitySync: () => true };
  rt2.facade.syncCapabilities = async () => {
    await syncGate2;
    return false;
  };
  const promptPromise2 = capStale.proxy.fromClient(
    request(1002, "session/prompt", { sessionId: "s", prompt: [{ type: "text", text: "hi" }] }),
  );
  await new Promise((r) => setTimeout(r, 15));
  capStale.proxy.markModelCatalogStale("MODEL_R4_SYNC");
  releaseSync2();
  await promptPromise2;
  assert.equal(
    capStale.agent.some((m) => m.method === "session/prompt"),
    false,
    "stale catalog latched during capability sync must block native dispatch",
  );
  assert.equal(
    capStale.client.find((m) => m.id === 1002)?.error?.data?.errorKind,
    "provider_model_not_found",
  );

  // 2. R4-#10: Another root active when s1 takes its cursor and finishing during memory recall
  // still latches attemptConcurrent on s1 from cursor capture through promotion.
  let releaseRecall;
  const recallGate = new Promise((resolve) => {
    releaseRecall = resolve;
  });
  const overlapH = harness({
    stepRetryDelaysMs: [],
    backend: () => classify(parseRecords(log404)),
  });
  await openedSession(overlapH.proxy, "s1");
  await overlapH.proxy.fromClient(
    request(20, "session/new", { cwd: "/work/repo", mcpServers: [] }),
  );
  await overlapH.proxy.fromAgent({ jsonrpc: "2.0", id: 20, result: { sessionId: "s2" } });
  // s2 starts first and is active when s1 takes its evidence cursor.
  await overlapH.proxy.fromClient(
    request(1004, "session/prompt", { sessionId: "s2", prompt: [{ type: "text", text: "s2" }] }),
  );
  const ovRt = await overlapH.proxy.runtime;
  let recalled = false;
  ovRt.memory = {
    recall: true,
    request: async () => {
      recalled = true;
      await recallGate;
      return { text: "" };
    },
  };
  const pS1 = overlapH.proxy.fromClient(
    request(1003, "session/prompt", { sessionId: "s1", prompt: [{ type: "text", text: "s1" }] }),
  );
  while (!recalled) await new Promise((r) => setTimeout(r, 5));
  // s2 logs a 404 and finishes completely while s1 is still awaiting memory recall!
  await overlapH.proxy.fromAgent({ jsonrpc: "2.0", id: 1004, result: { stopReason: "end_turn" } });
  assert.equal(overlapH.proxy.hasOtherActiveTurns("s1"), false, "s2 finished before s1 promotion");
  releaseRecall();
  await pS1;
  assert.equal(
    overlapH.proxy.turns.get("s1")?.attemptConcurrent,
    true,
    "s1 must record overlap from cursor boundary through recall promotion",
  );

  // 3. R4-#11 + R4-#14: Gap with [MODEL_NOT_FOUND, success] supersedes earlier 404 + owner warning AND recycles;
  // gap with [MODEL_NOT_FOUND, 401] preserves 401 auth failure while still latching staleModelCatalog.
  let recycled11a = 0;
  const gapSuperseded = harness({
    stepRetryDelaysMs: [0],
    recycle: () => {
      recycled11a += 1;
    },
    backend: (call) =>
      call === 0
        ? markSettledEndOffset(classify(parseRecords(log404)), 100)
        : markSettledEndOffset(classify(parseRecords(`${logMiss}\n${logOk}`)), 200),
  });
  await gapSuperseded.proxy.fromClient(
    request(1, "initialize", {
      clientCapabilities: { _meta: { "cowboy.dev/cleanRecycle": { v: 1 } } },
    }),
  );
  await gapSuperseded.proxy.fromAgent({ jsonrpc: "2.0", id: 1, result: {} });
  await gapSuperseded.proxy.fromClient(
    request(2, "session/new", { cwd: "/work/repo", mcpServers: [] }),
  );
  await gapSuperseded.proxy.fromAgent({ jsonrpc: "2.0", id: 2, result: { sessionId: "s" } });
  await gapSuperseded.proxy.fromClient(
    request(1005, "session/prompt", { sessionId: "s", prompt: [{ type: "text", text: "go" }] }),
  );
  await gapSuperseded.proxy.fromAgent({
    jsonrpc: "2.0",
    method: "session/update",
    params: {
      sessionId: "s",
      update: {
        sessionUpdate: "agent_message_chunk",
        content: {
          type: "text",
          text: "\n\u26a0 NOT_FOUND (code 404): Requested entity was not found.\n",
        },
      },
    },
  });
  await gapSuperseded.proxy.fromAgent({
    jsonrpc: "2.0",
    id: 1005,
    result: { stopReason: "end_turn" },
  });
  const r1005 = gapSuperseded.client.find((m) => m.id === 1005);
  assert.equal(
    r1005?.error,
    undefined,
    "later gap success must retire earlier 404 warning and succeed cleanly",
  );
  assert.equal(r1005?.result?.stopReason, "end_turn");
  assert.equal(r1005?.result?._meta?.cowboy?.recycle_worker, true);
  assert.equal(recycled11a, 1);

  const gapMissThen401 = harness({
    stepRetryDelaysMs: [0],
    backend: (call) =>
      call === 0
        ? markSettledEndOffset(classify(parseRecords(log404)), 100)
        : markSettledEndOffset(classify(parseRecords(`${logMiss}\n${log401}`)), 200),
  });
  await openedSession(gapMissThen401.proxy);
  await gapMissThen401.proxy.fromClient(
    request(1006, "session/prompt", { sessionId: "s", prompt: [{ type: "text", text: "go" }] }),
  );
  await gapMissThen401.proxy.fromAgent({
    jsonrpc: "2.0",
    id: 1006,
    result: { stopReason: "end_turn" },
  });
  const r1006 = gapMissThen401.client.find((m) => m.id === 1006);
  assert.equal(
    r1006?.error?.data?.errorKind,
    "provider_auth_failed",
    "later 401 in gap must not be hidden by earlier catalog miss",
  );
  assert.equal(gapMissThen401.proxy.staleModelCatalog, true);

  // 4. R4-#12: Structured 401 request_failure without executor line in backoff gap blocks auto-continue,
  // and in final error window blocks pre-dispatch zero-usage proof.
  const gapReq401 = harness({
    stepRetryDelaysMs: [0],
    backend: (call) =>
      call === 0
        ? markSettledEndOffset(classify(parseRecords(log404)), 100)
        : markSettledEndOffset(classify(parseRecords(logReq401)), 200),
  });
  await openedSession(gapReq401.proxy);
  await gapReq401.proxy.fromClient(
    request(1007, "session/prompt", { sessionId: "s", prompt: [{ type: "text", text: "go" }] }),
  );
  await gapReq401.proxy.fromAgent({ jsonrpc: "2.0", id: 1007, result: { stopReason: "end_turn" } });
  assert.equal(
    gapReq401.agent.some((m) => String(m.id).startsWith("cowboy-step-retry-")),
    false,
    "structured 401 request_failure in backoff gap must block auto-continue",
  );

  // 5. R4-#15: Isolated root with unparseable owner warning + anchored 404 declines auto-continue.
  const isoUnparseable = harness({
    stepRetryDelaysMs: [0],
    backend: classify(parseRecords(log404)),
  });
  await openedSession(isoUnparseable.proxy);
  await isoUnparseable.proxy.fromClient(
    request(1008, "session/prompt", { sessionId: "s", prompt: [{ type: "text", text: "go" }] }),
  );
  await isoUnparseable.proxy.fromAgent({
    jsonrpc: "2.0",
    method: "session/update",
    params: {
      sessionId: "s",
      update: {
        sessionUpdate: "agent_message_chunk",
        content: { type: "text", text: "\n\u26a0 Backend stopped unexpectedly.\n" },
      },
    },
  });
  await isoUnparseable.proxy.fromAgent({
    jsonrpc: "2.0",
    id: 1008,
    result: { stopReason: "end_turn" },
  });
  assert.equal(
    isoUnparseable.agent.some((m) => String(m.id).startsWith("cowboy-step-retry-")),
    false,
    "isolated turn with unparseable warning must not auto-continue",
  );
  assert.equal(
    isoUnparseable.client.find((m) => m.id === 1008)?.error?.message,
    "antigravity_turn_error",
  );

  // 6. R4-#19: Outstanding session/load RPC defers clean worker recycle so the caller is not EOF'd.
  let recycled19 = 0;
  const deferRecycle = harness({
    backend: classify(parseRecords(logMiss)),
    recycle: () => {
      recycled19 += 1;
    },
  });
  await deferRecycle.proxy.fromClient(
    request(1, "initialize", {
      clientCapabilities: { _meta: { "cowboy.dev/cleanRecycle": { v: 1 } } },
    }),
  );
  await deferRecycle.proxy.fromAgent({ jsonrpc: "2.0", id: 1, result: {} });
  await deferRecycle.proxy.fromClient(
    request(2, "session/new", { cwd: "/work/repo", mcpServers: [] }),
  );
  await deferRecycle.proxy.fromAgent({ jsonrpc: "2.0", id: 2, result: { sessionId: "s1" } });
  await deferRecycle.proxy.fromClient(
    request(1009, "session/prompt", { sessionId: "s1", prompt: [{ type: "text", text: "go" }] }),
  );
  // Another session/load is pending awaiting agy's response.
  await deferRecycle.proxy.fromClient(
    request(1010, "session/load", { sessionId: "s2", cwd: "/work/repo", mcpServers: [] }),
  );
  await deferRecycle.proxy.fromAgent({
    jsonrpc: "2.0",
    id: 1009,
    result: { stopReason: "end_turn" },
  });
  const r1009 = deferRecycle.client.find((m) => m.id === 1009);
  assert.equal(r1009?.error?.data?.errorKind, "provider_model_not_found");
  assert.equal(
    r1009?.error?.data?.cowboy?.recycle_worker,
    undefined,
    "outstanding session/load must block recycle_worker",
  );
  assert.equal(recycled19, 0, "outstanding session/load must defer requestRecycle");
  await deferRecycle.proxy.fromAgent({ jsonrpc: "2.0", id: 1010, result: { sessionId: "s2" } });
  assert.equal(deferRecycle.client.find((m) => m.id === 1010)?.result?.sessionId, "s2");

  // 7. R4-#21: Invalid second session/load (missing cwd) never resets an active replay budget,
  // and two valid overlapping session/loads for the same session are serialized with independent budgets.
  const dir21 = mkdtempSync(join(tmpdir(), "cowboy-r4-reopen-"));
  try {
    let callIdx = 0;
    const inj = harness({
      stepRetryDelaysMs: [0],
      recoveryStateDir: dir21,
      backend: () =>
        callIdx++ === 0 ? classify(parseRecords(log404)) : classify(parseRecords(logOk)),
    });
    await openedSession(inj.proxy);
    await inj.proxy.fromClient(
      request(1011, "session/prompt", { sessionId: "s", prompt: [{ type: "text", text: "go" }] }),
    );
    await inj.proxy.fromAgent({ jsonrpc: "2.0", id: 1011, result: { stopReason: "end_turn" } });
    const injected = inj.agent.find((m) => String(m.id).startsWith("cowboy-step-retry-"));
    const exactText = injected.params.prompt[0].text;
    await inj.proxy.fromAgent({
      jsonrpc: "2.0",
      id: injected.id,
      result: { stopReason: "end_turn" },
    });

    const rep = harness({ backend: classify(parseRecords(logOk)), recoveryStateDir: dir21 });
    await rep.proxy.fromClient(
      request(1012, "session/load", { sessionId: "s", cwd: "/work/repo", mcpServers: [] }),
    );
    const replayEcho = {
      jsonrpc: "2.0",
      method: "session/update",
      params: {
        sessionId: "s",
        update: { sessionUpdate: "user_message_chunk", content: { type: "text", text: exactText } },
      },
    };
    // Consume the 1 persisted recovery occurrence.
    await rep.proxy.fromAgent(replayEcho);
    // An invalid session/load (missing cwd) arrives mid-replay -> MUST NOT reset consumed budget!
    await rep.proxy.fromClient(request(1013, "session/load", { sessionId: "s" }));
    assert.ok(rep.client.find((m) => m.id === 1013)?.error);
    // A second valid overlapping session/load is serialized (not forwarded yet, doesn't reset budget).
    await rep.proxy.fromClient(
      request(1014, "session/load", { sessionId: "s", cwd: "/work/repo", mcpServers: [] }),
    );
    assert.equal(
      rep.agent.filter((m) => m.method === "session/load").length,
      1,
      "overlapping valid session/load for same session must serialize behind active reopen",
    );
    // Second identical copy in replay #1 is a genuine user paste -> MUST remain visible!
    await rep.proxy.fromAgent(replayEcho);
    assert.equal(
      rep.client.filter(
        (m) =>
          m.params?.update?.sessionUpdate === "user_message_chunk" &&
          m.params?.update?.content?.text === exactText,
      ).length,
      1,
      "invalid or queued second load must not replenish active replay's consumed budget",
    );
    // Finishing load #1 dispatches queued load #2 with its own fresh budget.
    await rep.proxy.fromAgent({ jsonrpc: "2.0", id: 1012, result: { sessionId: "s" } });
    assert.equal(rep.agent.filter((m) => m.method === "session/load").length, 2);
    await rep.proxy.fromAgent(replayEcho);
    assert.equal(
      rep.client.filter(
        (m) =>
          m.params?.update?.sessionUpdate === "user_message_chunk" &&
          m.params?.update?.content?.text === exactText,
      ).length,
      1,
      "second serialized load starts with its own fresh occurrence budget",
    );
    await rep.proxy.fromAgent({ jsonrpc: "2.0", id: 1014, result: { sessionId: "s" } });
  } finally {
    rmSync(dir21, { recursive: true, force: true });
  }
});

test("R5-M10 & R5-M12: overlapped gap evidence never erases failure and oversized warnings block auto-continue", async () => {
  const log404 =
    "E1201 14:15:17.817513 24675 errorreport.go:282] agent executor error: generating and executing: transport error (NotFound, HTTP 404): Requested entity was not found.";
  const logOk =
    "I1201 14:16:00.000000 24675 http_helpers.go:787] URL: https://daily-cloudcode-pa.googleapis.com/v1internal:streamGenerateContent?alt=sse Trace: 0x2 ResponseID: R2";
  const logMiss =
    "E1202 05:50:17.047414 44330 errorreport.go:282] agent executor error: generating and executing: unknown model key MODEL_R5_GAP: model not found";
  const logReq401 = [
    "E1202 05:50:18.000000 44330 http_helpers.go:412] Failed to make code assist backend request (https://daily-cloudcode-pa.googleapis.com/v1internal:streamGenerateContent?alt=sse): {",
    '  "error": { "code": 401, "status": "UNAUTHENTICATED" }',
    "}",
  ].join("\n");

  // 1a. R5-M10: sibling root overlaps during retry backoff; sibling's success
  // and 401 refusal in the shared log MUST NOT erase s1's original 404 failure
  // or turn it into end_turn or inject the sibling's 401 refusal.
  const overlapNoMiss = harness({
    stepRetryDelaysMs: [200],
    backend: (call) =>
      call === 0
        ? markSettledEndOffset(classify(parseRecords(log404)), 100)
        : markSettledEndOffset(classify(parseRecords(`${logOk}\n${logReq401}`)), 200),
  });
  await openedSession(overlapNoMiss.proxy);
  await overlapNoMiss.proxy.fromClient(
    request(2000, "session/new", { cwd: "/work/repo", mcpServers: [] }),
  );
  await overlapNoMiss.proxy.fromAgent({ jsonrpc: "2.0", id: 2000, result: { sessionId: "s2" } });
  await overlapNoMiss.proxy.fromClient(
    request(2001, "session/prompt", { sessionId: "s", prompt: [{ type: "text", text: "go" }] }),
  );
  const sDone = overlapNoMiss.proxy.fromAgent({
    jsonrpc: "2.0",
    id: 2001,
    result: { stopReason: "end_turn" },
  });
  await new Promise((r) => setTimeout(r, 15));
  await overlapNoMiss.proxy.fromClient(
    request(2002, "session/prompt", { sessionId: "s2", prompt: [{ type: "text", text: "other" }] }),
  );
  await sDone;
  const r2001 = overlapNoMiss.client.find((m) => m.id === 2001);
  assert.equal(
    r2001?.error?.data?.errorKind,
    "provider_step_failed",
    "R5-M10: sibling success/refusal in overlapped backoff gap must preserve original 404 step failure",
  );
  assert.equal(r2001?.error?.data?.cowboy?.antigravity_backend?.class, "ok");

  // 1b. R5-M10: process-wide MODEL_NOT_FOUND in overlapped gap still latches staleModelCatalog.
  const overlapWithMiss = harness({
    stepRetryDelaysMs: [200],
    backend: (call) =>
      call === 0
        ? markSettledEndOffset(classify(parseRecords(log404)), 100)
        : markSettledEndOffset(classify(parseRecords(`${logMiss}\n${logOk}`)), 200),
  });
  await openedSession(overlapWithMiss.proxy);
  await overlapWithMiss.proxy.fromClient(
    request(2010, "session/new", { cwd: "/work/repo", mcpServers: [] }),
  );
  await overlapWithMiss.proxy.fromAgent({ jsonrpc: "2.0", id: 2010, result: { sessionId: "s2" } });
  await overlapWithMiss.proxy.fromClient(
    request(2011, "session/prompt", { sessionId: "s", prompt: [{ type: "text", text: "go" }] }),
  );
  const sMissDone = overlapWithMiss.proxy.fromAgent({
    jsonrpc: "2.0",
    id: 2011,
    result: { stopReason: "end_turn" },
  });
  await new Promise((r) => setTimeout(r, 15));
  await overlapWithMiss.proxy.fromClient(
    request(2012, "session/prompt", { sessionId: "s2", prompt: [{ type: "text", text: "other" }] }),
  );
  await sMissDone;
  const r2011 = overlapWithMiss.client.find((m) => m.id === 2011);
  assert.equal(r2011?.error?.data?.errorKind, "provider_model_not_found");
  assert.equal(
    overlapWithMiss.proxy.staleModelCatalog,
    true,
    "R5-M10: process-wide staleModelCatalog detection still applies",
  );

  // 2. R5-M12: oversized (>2000 char) native warning is recognized as a warning
  // envelope (NOT prose that clears terminalNotice) and blocks auto-continue.
  const oversized = harness({
    stepRetryDelaysMs: [0],
    backend: classify(parseRecords(log404)),
  });
  await openedSession(oversized.proxy);
  await oversized.proxy.fromClient(
    request(2003, "session/prompt", { sessionId: "s", prompt: [{ type: "text", text: "go" }] }),
  );
  const longDetail = "x".repeat(2500);
  await oversized.proxy.fromAgent({
    jsonrpc: "2.0",
    method: "session/update",
    params: {
      sessionId: "s",
      update: {
        sessionUpdate: "agent_message_chunk",
        content: {
          type: "text",
          text: `\n\u26a0 INVALID_ARGUMENT (code 400): ${longDetail}\n`,
        },
      },
    },
  });
  await oversized.proxy.fromAgent({
    jsonrpc: "2.0",
    id: 2003,
    result: { stopReason: "end_turn" },
  });
  assert.equal(
    oversized.agent.some((m) => String(m.id).startsWith("cowboy-step-retry-")),
    false,
    "R5-M12: oversized native warning must NOT be treated as prose or allow auto-continue",
  );
  assert.equal(
    oversized.client.find((m) => m.id === 2003)?.error?.message,
    "antigravity_turn_error",
  );
  assert.equal(oversized.client.find((m) => m.id === 2003)?.error?.data?.errorKind, undefined);
});

test("Matrix and historical Cowboy prompt envelopes are hidden on replay", () => {
  for (const brand of ["matrix", "cowboy"]) {
    for (const tag of ["memory_context", "context_restated", "output_contract"]) {
      const content = { type: "text", text: `<${brand}_${tag}>\ninjected\n</${brand}_${tag}>` };
      assert.equal(injectedEcho({ sessionUpdate: "user_message_chunk", content }), true);
      assert.equal(injectedEcho({ sessionUpdate: "agent_message_chunk", content }), false);
    }
  }
});

test("historical step recovery replay retains exact digest and occurrence provenance", async () => {
  const stateDir = mkdtempSync(join(tmpdir(), "cowboy-recovery-legacy-"));
  try {
    const nonce = "11111111-1111-1111-1111-111111111111";
    const current = stepRecoveryBlock({ status: "NOT_FOUND", code: 404 }, nonce).text;
    const legacy = current.replaceAll("matrix_", "cowboy_").replaceAll("matrix-", "cowboy-");
    assert.ok(current.startsWith("<matrix_step_recovery>"));
    assert.ok(isStepRecoveryEnvelope(current));
    assert.ok(isStepRecoveryEnvelope(legacy));
    assert.equal(isStepRecoveryEnvelope(legacy.replace("cowboy-nonce:", "matrix-nonce:")), false);
    const hash = (text) => createHash("sha256").update(text).digest("hex");
    writeFileSync(
      join(stateDir, `${hash("s")}.json`),
      JSON.stringify({
        version: 2,
        counts: { [hash(legacy)]: 1 },
      }),
    );
    const { proxy } = harness({ recoveryStateDir: stateDir });
    const update = { sessionUpdate: "user_message_chunk", content: { type: "text", text: legacy } };
    assert.equal(proxy.isInjectedStepRecoveryEcho("s", update), true);
    assert.equal(proxy.isInjectedStepRecoveryEcho("s", update), false);
  } finally {
    rmSync(stateDir, { recursive: true, force: true });
  }
});

async function replyTurn(updates, options = {}, prompt = "go", params = {}) {
  const h = harness(options);
  const say = (update) =>
    h.proxy.fromAgent({
      jsonrpc: "2.0",
      method: "session/update",
      params: { sessionId: "s", update },
    });
  await h.proxy.fromClient(
    request(1, "session/prompt", {
      sessionId: "s",
      prompt: [{ type: "text", text: prompt }],
      ...params,
    }),
  );
  for (const update of updates) await say(update);
  const usage = { totalTokens: 30, inputTokens: 20, outputTokens: 10 };
  await h.proxy.fromAgent(nativePromptReply(1, usage));
  const retries = () => h.agent.filter((m) => String(m.id).startsWith("matrix-empty-reply-"));
  return { ...h, say, retries, usage, reply: () => h.client.find((m) => m.id === 1) };
}
const spoken = (text, messageId = "step-116") => ({
  sessionUpdate: "agent_message_chunk",
  messageId,
  content: { type: "text", text },
});
const thinking = {
  sessionUpdate: "agent_thought_chunk",
  content: { type: "text", text: "Initial assumption" },
};
const ranTool = {
  sessionUpdate: "tool_call",
  toolCallId: "t1",
  name: "search_web",
  status: "completed",
};

test("a turn that thinks and then writes only a newline continues once and returns the answer", async () => {
  const h = await replyTurn([thinking, spoken("\n")]);
  assert.equal(h.reply(), undefined, "the blank attempt must not finish the turn");
  assert.equal(h.retries().length, 1);
  const [block] = h.retries()[0].params.prompt;
  assert.ok(block.text.startsWith(STEP_RECOVERY_OPEN));
  assert.ok(!block.text.includes("go\n"), "the owner's prompt is never replayed");
  assert.ok(isStepRecoveryEnvelope(block.text));
  assert.equal(isStepRecoveryEnvelope(`${block.text}\nmine`), false);

  // agy echoes the internal prompt; the owner never sees it.
  const before = h.client.length;
  await h.say({ sessionUpdate: "user_message_chunk", content: block });
  assert.equal(h.client.length, before);

  await h.say(spoken("TDLib is a client library.", "step-118"));
  await h.proxy.fromAgent(nativePromptReply(h.retries()[0].id, h.usage));
  assert.equal(h.reply().result.stopReason, "end_turn");
  assert.equal(h.reply().result.usage.totalTokens, 60);
  assert.equal(h.retries().length, 1);
});

test("a turn still without a reply after its continuation fails visibly", async () => {
  for (const updates of [[thinking, spoken("\n")], [thinking], [spoken("Let me look."), ranTool]]) {
    const h = await replyTurn(updates);
    assert.equal(h.retries().length, 1);
    await h.say(spoken(" \n", "step-118"));
    await h.proxy.fromAgent(nativePromptReply(h.retries()[0].id, h.usage));
    assert.equal(h.retries().length, 1, "bounded to one continuation");
    assert.equal(h.reply().result, undefined);
    assert.equal(h.reply().error.message, "antigravity_turn_error");
    assert.match(h.reply().error.data.message, /without writing a reply/);
    assert.equal(JSON.stringify(h.reply().error.data).includes(`"totalTokens":60`), true);
  }
});

test("turns that answered, never ran the model, or were stopped are not continued", async () => {
  for (const updates of [
    [thinking, ranTool, spoken("Done.")],
    [thinking, spoken("Done."), thinking],
    [], // a native command without model activity
  ]) {
    const h = await replyTurn(updates);
    assert.equal(h.retries().length, 0);
    assert.equal(h.reply().result.stopReason, "end_turn");
  }

  const stopped = await replyTurn([thinking, spoken("\n")]);
  await stopped.proxy.fromClient({
    jsonrpc: "2.0",
    method: "session/cancel",
    params: { sessionId: "s" },
  });
  await stopped.proxy.fromAgent(nativePromptReply(stopped.retries()[0].id, stopped.usage));
  assert.equal(stopped.reply().result.stopReason, "cancelled");
  assert.equal(stopped.retries().length, 1);
});

test("network transport failures auto-continue with network backoff and fall back to antigravity_step_failed:unavailable", async () => {
  // Shape observed 2026-12-18 13:34 UTC when Hawk's egress briefly answered non-TLS bytes.
  const tail =
    'request failed: Post "https://daily-cloudcode-pa.googleapis.com/v1internal:streamGenerateContent?alt=sse": tls: first record does not look like a TLS handshake';
  const logTls = [
    "I1218 13:34:06.344841     457 http_helpers.go:824] URL: https://daily-cloudcode-pa.googleapis.com/v1internal:streamGenerateContent?alt=sse Trace: 0x77 ResponseID: R1",
    `E1218 13:34:17.709407     457 errorreport.go:282] agent executor error: generating and executing: ${tail}`,
    `E1218 13:34:17.710315     457 errorreport.go:282] generating and executing: ${tail}`,
  ].join("\n");
  const logOk =
    "I1218 13:35:10.000000     457 http_helpers.go:824] URL: https://daily-cloudcode-pa.googleapis.com/v1internal:streamGenerateContent?alt=sse Trace: 0x78 ResponseID: R2";
  const warn = (proxy) =>
    proxy.fromAgent({
      jsonrpc: "2.0",
      method: "session/update",
      params: {
        sessionId: "s",
        update: {
          sessionUpdate: "agent_message_chunk",
          content: {
            type: "text",
            text: `\n⚠ agent executor error: generating and executing: ${tail}\n`,
          },
        },
      },
    });

  // Recovers: the agy warning owns the failure, the proxy waits the network
  // backoff (not the 404/5xx one) and continues in-turn.
  const seq = [classify(parseRecords(logTls)), classify(parseRecords(logOk))];
  const ok = harness({
    backend: (call) => seq[call] ?? seq.at(-1),
    stepRetryDelaysMs: [60_000, 60_000],
    networkStepRetryDelaysMs: [0, 0],
  });
  await ok.proxy.fromClient(
    request(1, "initialize", { clientCapabilities: { session: { notices: true } } }),
  );
  await ok.proxy.fromClient(request(7, "session/prompt", { sessionId: "s", prompt: [] }));
  await warn(ok.proxy);
  await ok.proxy.fromAgent({ jsonrpc: "2.0", id: 7, result: { stopReason: "end_turn" } });
  const retry = ok.agent.find((m) => String(m.id).startsWith("cowboy-step-retry-"));
  assert.ok(retry, "network failure must auto-continue");
  assert.match(
    retry.params.prompt[0].text,
    /transient backend error \(Antigravity lost its network connection to the backend \(TLS handshake failed\)\.\)/,
  );
  await ok.proxy.fromAgent({ jsonrpc: "2.0", id: retry.id, result: { stopReason: "end_turn" } });
  const notices = ok.client
    .filter(
      (m) => m.params?.update?.sessionUpdate === "notice" && m.params.update.severity === "info",
    )
    .map((m) => m.params.update.title);
  assert.deepEqual(notices, [
    "Antigravity: retrying automatically after a network error (TLS handshake failed) (1/2)",
  ]);
  const reply = ok.client.find((m) => m.id === 7);
  assert.equal(reply?.error, undefined);
  assert.equal(reply?.result?.stopReason, "end_turn");

  // Persistent: two network retries, then the closed step-failure contract the
  // Controller recognizes (status UNAVAILABLE), never the opaque backend warning.
  const persistent = harness({
    backend: classify(parseRecords(logTls)),
    networkStepRetryDelaysMs: [0, 0],
  });
  await persistent.proxy.fromClient(
    request(1, "initialize", { clientCapabilities: { session: { notices: true } } }),
  );
  await persistent.proxy.fromClient(request(8, "session/prompt", { sessionId: "s", prompt: [] }));
  await warn(persistent.proxy);
  await persistent.proxy.fromAgent({ jsonrpc: "2.0", id: 8, result: { stopReason: "end_turn" } });
  for (const nth of [0, 1]) {
    const next = persistent.agent.filter((m) => String(m.id).startsWith("cowboy-step-retry-"))[nth];
    assert.ok(next, `retry ${nth + 1}`);
    await warn(persistent.proxy);
    await persistent.proxy.fromAgent({
      jsonrpc: "2.0",
      id: next.id,
      result: { stopReason: "end_turn" },
    });
  }
  assert.equal(
    persistent.agent.filter((m) => String(m.id).startsWith("cowboy-step-retry-")).length,
    2,
  );
  const failed = persistent.client.find((m) => m.id === 8);
  assert.equal(failed.error.message, `${STEP_FAILED_PREFIX}unavailable`);
  assert.equal(failed.error.data.errorKind, "provider_step_failed");
  assert.equal(
    failed.error.data.message,
    "Antigravity lost its network connection to the backend (TLS handshake failed).",
  );
  assert.deepEqual(failed.error.data.cowboy.antigravity_step_failure, {
    status: "UNAVAILABLE",
    code: null,
  });
});
