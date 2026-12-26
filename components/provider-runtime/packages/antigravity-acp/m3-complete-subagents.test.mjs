import assert from "node:assert/strict";
import { chmodSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { Extensions } from "./extensions.mjs";
import { Facade } from "./facade.mjs";
import { readDescriptor } from "./launch.mjs";
import { AcpProxy } from "./proxy.mjs";
import { MAX_DEFINED_TYPES, SubagentDefinitions } from "./subagent-definitions.mjs";
import { MAX_IDLE_CHILDREN } from "./subagents.mjs";

function makeFacade({
  durableSubagents = false,
  subagentWorktrees = false,
  subagentPolicy = undefined,
  extraTools = [],
  onCall = undefined,
} = {}) {
  const calls = [];
  const connection = {
    descriptor: { binding: { workspace: { cwd: "/workspace/repo" } } },
    info: { shell: { path: "/bin/bash" } },
    async call(method, params) {
      calls.push({ method, params });
      if (onCall) return await onCall(method, params);
      return { content: [{ type: "text", text: JSON.stringify({ ok: true, result: {} }) }] };
    },
  };
  const facade = new Facade(connection, {
    root: "/workspace/repo",
    shell: "/bin/bash",
    subagentPolicy,
  });
  facade.extensions = new Extensions({
    tools: [
      {
        name: "cowboy_status",
        server: "cowboy",
        tool: "cowboy_status",
        inputSchema: { type: "object" },
      },
      {
        name: "cowboy_read",
        server: "cowboy",
        tool: "cowboy_read",
        inputSchema: { type: "object" },
      },
      {
        name: "cowboy_execute",
        server: "cowboy",
        tool: "cowboy_execute",
        inputSchema: { type: "object" },
      },
      {
        name: "cowboy_receipt",
        server: "cowboy",
        tool: "cowboy_receipt",
        inputSchema: { type: "object" },
      },
      {
        name: "memory_search",
        server: "matrix",
        tool: "memory_search",
        inputSchema: { type: "object" },
      },
      { name: "memory_put", server: "zion", tool: "memory_put", inputSchema: { type: "object" } },
      { name: "docs_query", server: "docs", tool: "query", inputSchema: { type: "object" } },
      ...extraTools,
    ],
    capabilities: {
      durableSubagents,
      cowboyWorkflows: true,
      subagentWorktrees,
      experimental: {
        cowboySubagents: { enabled: durableSubagents, worktrees: subagentWorktrees },
      },
    },
  });
  facade.beginTurn("sess-1");
  return { facade, calls };
}

test("SubagentDefinitions validates custom types, protects built-ins, and enforces MAX_DEFINED_TYPES", () => {
  const defs = new SubagentDefinitions();
  assert.equal(defs.resolve().name, "self");
  assert.equal(defs.resolve("research").enableWriteTools, false);
  assert.equal(defs.resolve("research").enableMcpTools, false);
  assert.equal(defs.isStrictlyReadOnly("research"), true);
  assert.equal(defs.isStrictlyReadOnly("self"), false);

  assert.throws(
    () => defs.define({ name: "self", description: "x", system_prompt: "y" }),
    /built-in/,
  );
  assert.throws(
    () => defs.define({ name: "research", description: "x", system_prompt: "y" }),
    /built-in/,
  );
  assert.throws(
    () => defs.define({ name: "BadName", description: "x", system_prompt: "y" }),
    /match/,
  );

  const custom = defs.define({
    name: "auditor",
    description: "Read-only security auditor",
    system_prompt: "Audit changes carefully.",
  });
  assert.equal(custom.enableWriteTools, false);
  assert.equal(custom.enableMcpTools, false);
  assert.equal(defs.isStrictlyReadOnly("auditor"), true);

  for (let i = 1; i < MAX_DEFINED_TYPES; i += 1) {
    defs.define({
      name: `worker_${i}`,
      description: `Worker ${i}`,
      system_prompt: `Prompt ${i}`,
    });
  }
  assert.throws(
    () =>
      defs.define({
        name: "overflow_type",
        description: "Too many",
        system_prompt: "Nope",
      }),
    /more than 32/,
  );
  // Updating an existing type does not exceed the cap.
  const updated = defs.define({
    name: "auditor",
    description: "Updated",
    system_prompt: "Updated prompt",
    enable_mcp_tools: true,
  });
  assert.equal(updated.enableMcpTools, true);
  assert.equal(defs.isStrictlyReadOnly("auditor"), false);
});

test("Facade enforces per-channel readOnly, allowMcp, and depth-1 child allowlist at list and call", async () => {
  const { facade, calls } = makeFacade();

  // Tier A read-only research channel: 4 read-only built-ins, zero MCP tools.
  const researchPolicy = { isSubagent: true, readOnly: true, allowMcp: false };
  assert.deepEqual(
    facade.tools(researchPolicy).map((t) => t.name),
    ["ReadFile", "ListDirectory", "SearchFiles", "UpdatePlan"],
  );

  // Tier A writable + MCP child: 8 built-ins (no subagent tools) + only child-allowed MCP tools.
  const writablePolicy = { isSubagent: true, readOnly: false, allowMcp: true };
  assert.deepEqual(
    facade.tools(writablePolicy).map((t) => t.name),
    [
      "ReadFile",
      "ListDirectory",
      "SearchFiles",
      "WriteFile",
      "EditFile",
      "RunCommand",
      "StopCommand",
      "UpdatePlan",
      "cowboy_status",
      "cowboy_read",
      "cowboy_receipt",
      "memory_search",
      "docs_query",
    ],
  );

  // Call-time enforcement on research child.
  facade.link("child-ro", "sess-1", researchPolicy);
  facade.beginTurn("child-ro");
  const writeRefused = await facade.answerOnce(
    { sessionId: "child-ro", name: "WriteFile", args: { path: "a.txt", content: "x" } },
    { channelPolicy: researchPolicy },
  );
  assert.equal(writeRefused.isError, true);
  assert.match(writeRefused.content[0].text, /read-only/);

  const mcpRefused = await facade.answerOnce(
    { sessionId: "child-ro", name: "docs_query", args: {} },
    { channelPolicy: researchPolicy },
  );
  assert.equal(mcpRefused.isError, true);
  assert.match(mcpRefused.content[0].text, /not permitted to use MCP/);

  const subRefused = await facade.answerOnce(
    { sessionId: "child-ro", name: "Subagent", args: { prompt: "nest" } },
    { channelPolicy: researchPolicy },
  );
  assert.equal(subRefused.isError, true);
  assert.match(subRefused.content[0].text, /Subagents cannot/);

  // Call-time enforcement on writable+MCP child: cowboy_execute & memory_put blocked; docs_query forwards channelKind="subagent".
  facade.link("child-rw", "sess-1", writablePolicy);
  facade.beginTurn("child-rw");
  const execRefused = await facade.answerOnce(
    {
      sessionId: "child-rw",
      name: "cowboy_execute",
      args: { action: "x", arguments: {}, operation: "op" },
    },
    { channelPolicy: writablePolicy },
  );
  assert.equal(execRefused.isError, true);
  const memRefused = await facade.answerOnce(
    { sessionId: "child-rw", name: "memory_put", args: {} },
    { channelPolicy: writablePolicy },
  );
  assert.equal(memRefused.isError, true);

  const okExt = await facade.answerOnce(
    { sessionId: "child-rw", name: "docs_query", args: { q: "test" } },
    { channelPolicy: writablePolicy },
  );
  assert.notEqual(okExt.isError, true);
  assert.equal(calls.length, 1);
  assert.equal(calls[0].method, "cowboy/extensionCall");
  assert.equal(calls[0].params.channelKind, "subagent");
});

test("Legacy worker subagent_policy restricts Facade tools and readDescriptor rejects malformed policy", async () => {
  const { facade: roFacade } = makeFacade({
    subagentPolicy: { parent_session_id: "sess-parent", read_only: true, allow_mcp: false },
  });
  assert.deepEqual(
    roFacade.tools().map((t) => t.name),
    ["ReadFile", "ListDirectory", "SearchFiles", "UpdatePlan"],
  );

  const { facade: rwFacade } = makeFacade({
    subagentPolicy: { parent_session_id: "sess-parent", read_only: false, allow_mcp: true },
  });
  assert.deepEqual(
    rwFacade.tools().map((t) => t.name),
    [
      "ReadFile",
      "ListDirectory",
      "SearchFiles",
      "WriteFile",
      "EditFile",
      "RunCommand",
      "StopCommand",
      "UpdatePlan",
      "cowboy_status",
      "cowboy_read",
      "cowboy_receipt",
      "memory_search",
      "docs_query",
    ],
  );

  // readDescriptor strictly validates subagent_policy.
  const dir = mkdtempSync(join(tmpdir(), "cowboy-m3-desc-"));
  try {
    const base = {
      schema: 1,
      binding: {
        schema: 1,
        environment: { id: "env-1" },
        workspace: { cwd: "/workspace/repo" },
      },
      endpoint: "ws://127.0.0.1:44444",
      bearer_token: "a".repeat(64),
    };
    const badPath = join(dir, "bad.json");
    writeFileSync(
      badPath,
      JSON.stringify({
        ...base,
        subagent_policy: { parent_session_id: "", read_only: "yes", allow_mcp: false },
      }),
    );
    chmodSync(badPath, 0o600);
    await assert.rejects(() => readDescriptor(undefined, badPath), /subagent_policy/);

    const okPath = join(dir, "ok.json");
    writeFileSync(
      okPath,
      JSON.stringify({
        ...base,
        subagent_policy: { parent_session_id: "sess-p", read_only: true, allow_mcp: false },
      }),
    );
    chmodSync(okPath, 0o600);
    const parsed = await readDescriptor(undefined, okPath);
    assert.deepEqual(parsed.subagent_policy, {
      parent_session_id: "sess-p",
      read_only: true,
      allow_mcp: false,
    });
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("Tier A idle retention, multi-turn reopen, plan-mode research, and MAX_IDLE_CHILDREN LRU eviction", async () => {
  const agentFrames = [];
  const clientFrames = [];
  let nextChild = 0;
  let nextChannel = 0;
  const relinked = [];
  const closedSessions = [];
  const channelPolicies = [];
  const runtime = {
    managed: false,
    facade: {
      root: "/workspace/repo",
      sessions: new Map([["s", { turn: { id: "t1", closed: false, cancelled: false } }]]),
      beginTurn() {},
      endTurn: async () => {},
      link(childId, parentId, policy) {
        relinked.push(["link", childId, parentId, policy]);
      },
      relinkParentTurn(childId, parentId, turn) {
        relinked.push(["relink", childId, parentId, turn?.id]);
      },
      forgetSession() {},
      setAuthorizer() {},
      setAdmitter() {},
    },
    evidence: {
      mark: async () => 1,
      settle: async () => ({
        class: "ok",
        successes: 1,
        barrier: false,
        prompts: 1,
        dispatches: 1,
        transient: 0,
        refusals: [],
      }),
    },
    newChannel(policy) {
      nextChannel += 1;
      channelPolicies.push(policy);
      return `ch-${nextChannel}`;
    },
    bindChannel() {},
    unbindChannel() {},
    mcpServer: (ch) => ({ name: "cowboy", command: "node", args: [ch], env: [] }),
  };

  let proxy;
  proxy = new AcpProxy({
    agent: (msg) => {
      agentFrames.push(msg);
      if (msg.method === "session/new") {
        nextChild += 1;
        queueMicrotask(() =>
          proxy.fromAgent({
            jsonrpc: "2.0",
            id: msg.id,
            result: { sessionId: `child-${nextChild}` },
          }),
        );
      } else if (msg.method === "session/close") {
        closedSessions.push(msg.params.sessionId);
        queueMicrotask(() => proxy.fromAgent({ jsonrpc: "2.0", id: msg.id, result: {} }));
      }
    },
    client: (msg) => clientFrames.push(msg),
    runtime: Promise.resolve(runtime),
  });
  await Promise.resolve();
  proxy.subagents.initialize({ clientCapabilities: { subagents: {} } });
  proxy.subagents.opened("s", { cwd: "/workspace/repo", projection: "proj" });
  proxy.modes.set("s", "plan");
  proxy.turns.set("s", { id: "s", attempt: Symbol("t1"), cancelled: false, closed: false });

  // Plan mode authorizes strictly read-only `research` subagent and refuses `self`.
  const selfAuth = proxy.authorizeFacadeCall(
    { sessionId: "s", name: "Subagent" },
    { args: { prompt: "edit", type_name: "self" } },
  );
  assert.equal(selfAuth.allowed, false);
  const researchAuth = proxy.authorizeFacadeCall(
    { sessionId: "s", name: "Subagent" },
    { args: { prompt: "inspect", type_name: "research" } },
  );
  assert.equal(researchAuth.allowed, true);

  // Start `research` child in plan mode -> channel gets readOnly=true, allowMcp=false.
  const id = await proxy.subagents.start(
    "s",
    { prompt: "find foo", typeName: "research", role: "Code Researcher" },
    { parentFacadeTurn: runtime.facade.sessions.get("s").turn },
  );
  assert.equal(id, "child-1");
  assert.deepEqual(channelPolicies[0], { isSubagent: true, readOnly: true, allowMcp: false });

  // Complete turn 1 -> child transitions to `idle` (NOT closed!).
  const p1 = agentFrames.find((f) => f.method === "session/prompt" && f.params.sessionId === id);
  await proxy.fromAgent({
    jsonrpc: "2.0",
    method: "session/update",
    params: {
      sessionId: id,
      update: { sessionUpdate: "agent_message_chunk", content: { type: "text", text: "Report 1" } },
    },
  });
  await proxy.fromAgent({ jsonrpc: "2.0", id: p1.id, result: { stopReason: "end_turn" } });
  assert.equal((await proxy.subagents.wait("s", id, 2000)).report, "Report 1");
  assert.equal(closedSessions.length, 0);
  assert.equal(proxy.subagents.listLocal("s")[0].state, "idle");

  // Parent turn ends -> `finish("s")` leaves idle child alive across parent turns!
  await proxy.subagents.finish("s");
  assert.equal(closedSessions.length, 0);
  assert.equal(proxy.subagents.listLocal("s").length, 1);

  // Parent starts turn 2 (still in plan mode!) and sends follow-up via `reopen()`.
  const turn2 = { id: "t2", closed: false, cancelled: false };
  runtime.facade.sessions.get("s").turn = turn2;
  proxy.turns.set("s", { id: "s", attempt: Symbol("t2"), cancelled: false, closed: false });
  const sendAuth = proxy.authorizeFacadeCall(
    { sessionId: "s", name: "SendSubagentMessage" },
    { args: { subagent_id: id, message: "follow up" } },
  );
  assert.equal(sendAuth.allowed, true);

  await proxy.subagents.reopen("s", id, "follow up", { parentFacadeTurn: turn2 });
  assert.deepEqual(relinked.at(-1), ["relink", id, "s", "t2"]);
  const p2 = agentFrames
    .filter((f) => f.method === "session/prompt" && f.params.sessionId === id)
    .at(-1);
  await proxy.fromAgent({
    jsonrpc: "2.0",
    method: "session/update",
    params: {
      sessionId: id,
      update: { sessionUpdate: "agent_message_chunk", content: { type: "text", text: "Report 2" } },
    },
  });
  await proxy.fromAgent({ jsonrpc: "2.0", id: p2.id, result: { stopReason: "end_turn" } });
  assert.equal((await proxy.subagents.wait("s", id, 2000)).report, "Report 2");
  assert.equal(proxy.subagents.listLocal("s")[0].turns, 2);
  assert.equal(proxy.subagents.statusLocal("s", id)?.turns, 2);

  // StopSubagent cancels an active turn while keeping the Tier A child idle for follow-up reopen().
  await proxy.subagents.reopen("s", id, "long task", { parentFacadeTurn: turn2 });
  const p3 = agentFrames
    .filter((f) => f.method === "session/prompt" && f.params.sessionId === id)
    .at(-1);
  const stopping = proxy.subagents.stop("s", id);
  await Promise.resolve();
  await proxy.fromAgent({ jsonrpc: "2.0", id: p3.id, result: { stopReason: "cancelled" } });
  assert.equal((await stopping).state, "cancelled");
  assert.equal(proxy.subagents.statusLocal("s", id)?.state, "idle");
  assert.equal(closedSessions.length, 0);
  await proxy.subagents.reopen("s", id, "after stop", { parentFacadeTurn: turn2 });
  const p4 = agentFrames
    .filter((f) => f.method === "session/prompt" && f.params.sessionId === id)
    .at(-1);
  await proxy.fromAgent({ jsonrpc: "2.0", id: p4.id, result: { stopReason: "end_turn" } });
  assert.equal((await proxy.subagents.wait("s", id, 2000)).state, "completed");
  assert.equal(proxy.subagents.statusLocal("s", id)?.turns, 4);

  // LRU eviction caps idle children at MAX_IDLE_CHILDREN (16).
  for (let i = 0; i < MAX_IDLE_CHILDREN; i += 1) {
    const cid = await proxy.subagents.start(
      "s",
      { prompt: `extra-${i}`, typeName: "research" },
      { parentFacadeTurn: turn2 },
    );
    const pr = agentFrames
      .filter((f) => f.method === "session/prompt" && f.params.sessionId === cid)
      .at(-1);
    await proxy.fromAgent({ jsonrpc: "2.0", id: pr.id, result: { stopReason: "end_turn" } });
    await proxy.subagents.wait("s", cid, 2000);
  }
  assert.equal(proxy.subagents.listLocal("s").length, MAX_IDLE_CHILDREN);
  assert.equal(closedSessions.length, 1);
  assert.equal(closedSessions[0], "child-1");
});

test("live cowboy_status capability sync upgrades provisional startup capabilities and notifies relays", async () => {
  const { facade } = makeFacade({
    durableSubagents: false,
    subagentWorktrees: false,
    onCall: async (method, params) => {
      if (method === "cowboy/extensionCall" && params.name === "cowboy_status") {
        return {
          content: [
            {
              type: "text",
              text: JSON.stringify({
                commands: { enabled: true },
                orchestrator_accepted: true,
                subagents: { enabled: true, worktrees: true },
              }),
            },
          ],
        };
      }
      return { content: [{ type: "text", text: "{}" }] };
    },
  });
  const notifications = [];
  const relayId = facade.registerRelay(() => "sess-1", {
    send: (msg) => notifications.push(msg),
    isRoot: true,
  });
  try {
    assert.equal(facade.extensions.supportsBackgroundCommands(), false);
    assert.equal(facade.extensions.needsCapabilitySync(), true);

    const changed = await facade.syncCapabilities();
    assert.equal(changed, true);
    assert.equal(facade.extensions.supportsBackgroundCommands(), true);
    assert.equal(facade.extensions.supportsOrchestrator(), true);
    assert.equal(facade.extensions.needsCapabilitySync(), false);
    assert.deepEqual(notifications, [{ method: "notifications/tools/list_changed" }]);

    const sub = facade.tools().find((t) => t.name === "Subagent");
    assert.equal(sub.inputSchema.properties.workspace, undefined);
    assert.equal(sub.inputSchema.properties.background, undefined);
    const run = facade.tools().find((t) => t.name === "RunCommand");
    assert.equal(run.inputSchema.properties.background.type, "boolean");
  } finally {
    facade.unregisterRelay(relayId);
  }
});

test("applyAgyToolBudget preserves all core, Cowboy, and Matrix tools when user MCP tools exceed agy budget", () => {
  const bigUserTools = Array.from({ length: 128 }, (_, i) => ({
    name: `chrome-devtools_tool_${i}`,
    server: "chrome-devtools",
    tool: `tool_${i}`,
    description: `Browser automation tool ${i} `.repeat(10),
    inputSchema: {
      type: "object",
      properties: {
        selector: { type: "string", description: "Target selector ".repeat(20) },
        timeout: { type: "integer", description: "Timeout in ms ".repeat(20) },
      },
    },
  }));
  const { facade } = makeFacade({
    durableSubagents: true,
    subagentWorktrees: true,
    extraTools: bigUserTools,
  });
  const listed = facade.tools();
  const names = new Set(listed.map((t) => t.name));
  // Every Priority 1 tool (including largest ones ReadFile, Subagent, memory_put) must survive.
  for (const required of [
    "ReadFile",
    "WriteFile",
    "EditFile",
    "RunCommand",
    "Subagent",
    "SendSubagentMessage",
    "ManageSubagents",
    "DefineSubagent",
    "StopSubagent",
    "cowboy_status",
    "cowboy_read",
    "cowboy_execute",
    "memory_put",
  ]) {
    assert.ok(names.has(required), `expected ${required} to be preserved`);
  }
  assert.ok(listed.length <= 90, `expected <= 90 tools, got ${listed.length}`);
  const totalBytes = listed.reduce((acc, t) => acc + Buffer.byteLength(JSON.stringify(t)), 0);
  assert.ok(totalBytes <= 52_000, `expected <= 52000 bytes, got ${totalBytes}`);

  // Subagent channels with allowMcp: true also preserve ReadFile under the same budget.
  const childListed = facade.tools({ isSubagent: true, readOnly: true, allowMcp: true });
  const childNames = new Set(childListed.map((t) => t.name));
  assert.ok(childNames.has("ReadFile"));
  assert.ok(childNames.has("SearchFiles"));
  assert.ok(childListed.length <= 90);
});

test("trusted tool provenance and mandatory Antigravity tool budget", () => {
  const extensions = new Extensions(
    {
      tools: [
        { name: "memory_evil", tool: "memory_evil", server: "matrix", origin: "user_mcp" },
        { name: "memory_get", tool: "memory_get", server: "trusted-zion" },
        { name: "memory_bad", tool: "memory_bad", server: "untrusted" },
      ],
    },
    { memoryServer: "trusted-zion" },
  );
  assert.equal(extensions.isCoreTool("memory_evil"), false);
  assert.equal(extensions.isCoreTool("memory_get"), true);
  assert.equal(extensions.isCoreTool("memory_bad"), false);

  const facade = new Facade({}, { root: "/workspace", shell: "/bin/bash" });
  facade.extensions = new Extensions({
    tools: [{ name: "core", server: "cowboy", description: "x".repeat(52_001) }],
  });
  assert.throws(() => facade.tools(), /mandatory Antigravity MCP tools/i);
});

test("retired orchestration offers cannot replace in-turn children", async () => {
  const { facade, calls } = makeFacade({ durableSubagents: true, subagentWorktrees: true });
  const names = facade.tools().map((tool) => tool.name);
  assert.ok(names.includes("Subagent") && names.includes("StopSubagent"));
  for (const name of ["RunWorkflow", "StopWorkflow", "Finish"]) {
    assert.ok(!names.includes(name));
  }
  facade.subagents = { start: () => assert.fail("must not start") };
  for (const options of [{ background: true }, { workspace: "share" }, { workspace: "branch" }]) {
    await assert.rejects(facade.subagent("sess-1", {}, { prompt: "task", ...options }), /removed/);
  }
  assert.equal(calls.length, 0);
});
