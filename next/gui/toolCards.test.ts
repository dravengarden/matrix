import { expect, test } from "bun:test";
import { describe } from "./toolCards.ts";
import { Projection, shown, type Envelope, type Frame } from "./wire.ts";

// The original page's cards; loaded by name, as they have their own compiler rules.
const attention = "../../web/src/desktop/attention/attentionRequests.ts";
const selectors = "../../web/src/deriveTailSelectors.ts";
const { permissionAttention }: { permissionAttention: (owner: unknown, item: Pending, call: unknown) =>
  { subject: string; risk: string } } = await import(attention);
const { pendingPermissions }: { pendingPermissions: (timeline: readonly unknown[]) => Pending[] } =
  await import(selectors);
interface Pending { readonly title: string }

const session = "s";
const frame = (position: number, event: unknown, worker = "w") => ({
  position,
  frame: JSON.stringify({
    type: "runtime",
    frame: { type: "worker_event", session_id: session, worker_epoch: worker, sequence: position, event },
  }),
}) as unknown as Frame;

function envelopes(frames: readonly Frame[]): Envelope[] {
  const projection = new Projection();
  return frames.flatMap((stored) => {
    const result = shown(session, stored);
    return result.tag === "envelope" && projection.keep(result.envelope)
      ? [projection.questions.project(result.envelope, stored)] : [];
  });
}

const options = [{ optionId: "allow", kind: "allow_once" }, { optionId: "deny", kind: "reject_once" }];

// The original page's own card, from the frames of one request.
function card(...frames: Frame[]) {
  const rows = envelopes(frames);
  const item = pendingPermissions(rows)[0];
  const request = rows.findLast((row) => row.kind === "permission_request");
  if (item === undefined || request?.kind !== "permission_request") throw new Error("no open request");
  expect(request.options).toEqual(options);
  const owner = { sessionId: session, sessionLabel: "S", provider: "", who: "S", where: "" };
  const { subject, risk } = permissionAttention(owner, item, request.tool_call);
  // Phone and desktop say the same.
  expect(item.title).toBe(subject);
  return { subject, risk };
}

const lazy = (tool: string, args: unknown, server = "matrix"): Frame =>
  frame(1, { event: "permission_request", request_id: "r", options, tool_call: {
    toolCallId: "t", name: "call_mcp_tool", title: `MCP Tool ${tool}`, kind: "execute",
    rawInput: { ServerName: server, ToolName: tool, Arguments: args },
  } });
const start = (arguments_: unknown) => ({ action: "calls.start", arguments: arguments_, operation: "op-1" });

test("the card of a Matrix tool shows its action and arguments", () => {
  expect(card(lazy("matrix_execute", start({ provider: "codex", purpose: "task", text: "Run nothing." })))).toEqual({
    subject: "matrix · matrix_execute · calls.start\nprovider: codex\npurpose: task\ntext: Run nothing.\noperation: op-1",
    risk: "write",
  });
});

test("Codex names only the call, the arguments come from its announcement", () => {
  const announced = (id: string, tool: string, args: unknown, worker?: string) => frame(1, { event: "update", update: {
    sessionUpdate: "tool_call", toolCallId: id, title: "mcp", kind: "execute", status: "in_progress",
    rawInput: { server: "matrix", tool, arguments: args },
  } }, worker);
  const ask = frame(3, { event: "permission_request", request_id: "r", options, tool_call: {
    toolCallId: "t", kind: "execute", status: "pending", title: "Run MCP tool?",
  } });
  expect(card(announced("t", "matrix_execute", start({ purpose: "task" })), ask).subject)
    .toBe("matrix · matrix_execute · calls.start\npurpose: task\noperation: op-1");
  // Another call, or the same number in another worker, says nothing about this one.
  expect(card(announced("u", "matrix_read", { help: "calls" }), ask)).toEqual({ subject: "Run MCP tool?", risk: "write" });
  expect(card(announced("t", "matrix_read", { help: "calls" }, "old"), ask).subject).toBe("Run MCP tool?");
});

test("only the reading tools of Matrix are labelled as reading", () => {
  for (const [tool, args, server, risk] of [
    ["matrix_read", { help: "calls" }, "matrix", "read"],
    ["matrix_status", {}, "matrix", "read"],
    ["cowboy_receipt", { domain: "calls", operation: "o" }, "cowboy", "read"],
    ["matrix_execute", { action: "calls.result", arguments: { call: "c" }, operation: "o" }, "matrix", "read"],
    ["matrix_execute", start({}), "matrix", "write"],
    ["matrix_execute", { action: "calls.cancel", arguments: { call: "c" }, operation: "o" }, "matrix", "write"],
    ["read", {}, "matrix", "write"],
    ["matrix_read", {}, "other", "write"],
    ["delete_all", {}, "docs", "write"],
  ] as const) expect([tool, server, card(lazy(tool, args, server)).risk]).toEqual([tool, server, risk]);
  // A production word keeps the stronger label of the original page.
  expect(card(lazy("matrix_read", { help: "deploy" })).risk).toBe("production");
});

test("secrets stay hidden and a cut is announced", () => {
  const { subject } = card(lazy("matrix_execute", start({
    title: "t",
    api_key: "plain-value-1",
    nested: { password: ["plain-value-2"], ok: "seen" },
    text: "curl -H 'Authorization: Bearer abcdefghijkl-3' https://me:pw-4@host/ TOKEN=tail-5 sk-abcdefghijklmnopqrstuv " +
      "x".repeat(9000),
  })));
  for (const secret of ["plain-value", "abcdefghijkl", "pw-4", "tail-5"]) expect(subject).not.toContain(secret);
  expect(subject).toContain("seen");
  expect(subject).toMatch(/\[\d+ more characters not shown\]/u);
  expect(subject.length).toBeLessThan(8200);
});

test("anything unclear keeps the request as it came", () => {
  for (const tool of [
    { title: "ls", rawInput: { command: "ls" } },
    { title: "MCP Tool x", rawInput: { ServerName: "a", ToolName: "x", tool: "y", Arguments: {} } },
    { title: "MCP Tool x", rawInput: { ServerName: "a", ToolName: "x", Arguments: "{broken" } },
    { title: "MCP Tool x", rawInput: { ServerName: "a", ToolName: "x", Arguments: {}, arguments: { b: 1 } } },
    { title: "MCP Tool x", rawInput: { ServerName: "a\nb", ToolName: "x", Arguments: {} } },
    "text",
  ]) expect(describe(tool)).toBe(tool);
});
