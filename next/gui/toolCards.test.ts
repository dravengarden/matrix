import { readObject, readFrame } from "./fixture/inspect.ts";
import { expect, test } from "bun:test";
import { record } from "../crates/service/contract.generated.ts";
import { describe } from "./toolCards.ts";
import { Projection, shown, type Envelope, type Frame } from "./wire.ts";

const session = "s";
const frame = (position: number, event: unknown, worker = "w") => readFrame({
  position,
  frame: JSON.stringify({
    type: "runtime",
    frame: { type: "worker_event", session_id: session, worker_epoch: worker, sequence: position, event },
  }),
});

function envelopes(frames: readonly Frame[]): Envelope[] {
  const projection = new Projection();
  return frames.flatMap((stored) => {
    const result = shown(session, stored);
    return result.tag === "envelope" && projection.keep(result.envelope)
      ? [projection.questions.project(result.envelope, stored)] : [];
  });
}

const options = [{ optionId: "allow", kind: "allow_once" }, { optionId: "deny", kind: "reject_once" }];

// What the page takes for its card: the title as the subject and the declared risk.
function card(...frames: Frame[]) {
  const request = envelopes(frames).findLast((row) => row.kind === "permission_request");
  if (request?.kind !== "permission_request" || !record(request.tool_call)) throw new Error("no open request");
  expect(request.options).toEqual(options);
  return { subject: request.tool_call["title"], risk: request.tool_call["risk"] };
}

const lazy = (tool: string, args: unknown, server = "matrix"): Frame =>
  frame(1, { event: "permission_request", request_id: "r", options, tool_call: {
    toolCallId: "t", name: "call_mcp_tool", title: `MCP Tool ${tool}`, kind: "execute",
    rawInput: { ServerName: server, ToolName: tool, Arguments: args },
  } });
const start = (arguments_: unknown) => ({ action: "calls.start", arguments: arguments_, operation: "op-1" });

test("the card of a Matrix tool shows its action and arguments", () => {
  expect(card(lazy("matrix_execute", start({ provider: "codex", purpose: "task", text: "Run nothing.\nThen stop." })))).toEqual({
    subject: [
      "matrix · matrix_execute · calls.start",
      'operation: "op-1"',
      "arguments:",
      '  provider: "codex"',
      '  purpose: "task"',
      "  text: 2 lines, 23 characters",
      "  │ Run nothing.",
      "  │ Then stop.",
    ].join("\n"),
    risk: "write",
  });
});

test("two different calls never read the same", () => {
  const same = [
    // A text that imitates a field, a mark, a frame or a notice.
    [{ text: "Check", title: "Note\ntitle: Review" }, { text: "Check\ntitle: Note", title: "Review" }],
    [{ text: "a", title: "b" }, { text: 'a"\ntitle: "b' }],
    [{ text: "a\n│ b" }, { text: "a\nb" }],
    [{ text: "⟦tab⟧" }, { text: "\t" }],
    [{ text: "7" }, { text: 7 }],
    [{ text: "null" }, { text: null }],
    [{ text: "" }, {}],
    [{ list: ["a", "b"] }, { list: "[\"a\",\"b\"]" }],
    [{ list: ["a\",\"b"] }, { list: ["a", "b"] }],
    // The end of a long text, and of a long line.
    [{ text: "x".repeat(2100) + "A" }, { text: "x".repeat(2100) + "B" }],
    [{ text: "line\n".repeat(4000) + "A" }, { text: "line\n".repeat(4000) + "B" }],
    [{ a: "x".repeat(9000), b: 1 }, { a: "x".repeat(9000), b: 2 }],
    [{ text: "x".repeat(150) }, { text: "x".repeat(100) + "\n" + "x".repeat(50) }],
    // What has no look of its own.
    [{ text: "a b" }, { text: "a\u00a0b" }],
    [{ text: "ab" }, { text: "a\u200bb" }],
    [{ text: "ab" }, { text: "a\u202eb" }],
    [{ text: "a" }, { text: "a  " }],
    [{ text: "a\nb" }, { text: "a\r\nb" }],
    // Only a value that looks like a secret differs.
    [{ api_key: "One_1" }, { api_key: "Two_2" }],
    [{ text: "--password DEMO_ONE" }, { text: "--password DEMO_TWO" }],
    [{ operation: "a" }, { "operation ": "a" }],
  ];
  for (const [one, two] of same) {
    const cards = [one, two].map((args) => card(lazy("matrix_execute", start(args))).subject);
    expect(cards[0]).not.toBe(cards[1]);
    // The same again from the generic form, and from arguments sent as text.
    const plain = [one, two].map((args) => card(lazy("write", args, "docs")).subject);
    expect(plain[0]).not.toBe(plain[1]);
  }
  expect(card(lazy("write", '{"a":1,"a":2}', "docs")).subject).toContain('"{"a":1,"a":2}"');
  expect(card(lazy("write", '{ "a": 2 }', "docs")).subject).toBe("docs · write\narguments:\n  a: 2");
});

test("random texts always read differently", () => {
  let seed = 7;
  const next = (limit: number) => (seed = (seed * 48271) % 2147483647) % limit;
  const signs = ["a", "b", " ", "  ", "\n", '"', "\\", ":", "│", "┆", "⟦", "⟧", "\t", "token=", "A1", "--secret ", "{", ",", "\u200b", "x".repeat(99)];
  const seen = new Map<unknown, string>();
  for (let round = 0; round < 6000; round++) {
    const part = () => Array.from({ length: next(6) }, () => signs[next(signs.length)]).join("");
    const args = Boolean(next(2)) === true ? { text: part(), title: part() } : { text: part() + part() };
    const { subject } = card(lazy("matrix_execute", start(args)));
    const source = JSON.stringify(args);
    expect(seen.get(subject) ?? source).toBe(source);
    seen.set(subject, source);
  }
  expect(seen.size).toBeGreaterThan(3000);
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
    .toBe('⟦Input from the tool announcement.⟧\nmatrix · matrix_execute · calls.start\noperation: "op-1"\narguments:\n  purpose: "task"');
  // Another call, or the same number in another worker, says nothing about this one.
  const unknown = 'Run MCP tool?\n⟦The arguments of call "t" are not known here.⟧';
  expect(card(announced("u", "matrix_read", { help: "calls" }), ask)).toEqual({ subject: unknown, risk: undefined });
  expect(card(announced("t", "matrix_read", { help: "calls" }, "old"), ask).subject).toBe(unknown);
  // The last announcement counts, also when it no longer names a tool.
  const later = frame(2, { event: "update", update: { sessionUpdate: "tool_call_update", toolCallId: "t", rawInput: { other: 1 } } });
  expect(card(announced("t", "matrix_read", { help: "calls" }), later, ask).subject).toBe(unknown);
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
});

test("a risk the request declares stays", () => {
  const request = { title: "x", rawInput: { server: "matrix", tool: "matrix_read", arguments: {} } };
  expect(describe(request)).toMatchObject({ risk: "read" });
  expect(describe({ ...request, risk: "production" })).toMatchObject({ risk: "production" });
  expect(describe({ ...request, _meta: { risk: "write" } })).toMatchObject({ risk: "write" });
});

test("nothing is hidden, also no secret", () => {
  for (const word of ["PREVIEW", "ARCHIVE"]) {
    const text = `Use token=${word} to select the action, then Show --token -R --password DEMO_ONLY`;
    const { subject } = card(lazy("matrix_execute", start({ text, api_key: "Plain-value-1", list: [{ password: "Plain-value-2" }] })));
    expect(subject).toContain(`  text: "${text}"`);
    expect(subject).toContain('  api_key: "Plain-value-1"\n  list: [{"password":"Plain-value-2"}]');
  }
});

test("a command beside a call does not take the place of its card", () => {
  for (const key of ["command", "cmd"]) {
    const input = { ServerName: "docs", ToolName: "write", Arguments: { text: "A" }, [key]: "ls" };
    const told = describe({ title: "MCP Tool write", rawInput: input });
    // The desktop card prefers rawInput.command to the title.
    expect(told).toMatchObject({ title: `docs · write\narguments:\n  text: "A"\nalso in the request:\n  ${key}: "ls"` });
    expect(record(told) && record(told["rawInput"]) && key in told["rawInput"]).toBe(false);
  }
});

test("deep arguments are shown too", () => {
  const deep = (last: string) => readObject('{"a":'.repeat(200) + JSON.stringify(last) + "}".repeat(200));
  const subjects = ["A", "B\u200b"].map((last) => String(card(lazy("write", { deep: deep(last) }, "docs")).subject));
  expect(subjects[0]).toContain('"A"');
  expect(subjects[1]).toContain('"B⟦U+200B⟧"');
});

test("a very long text is shown whole and does not hold up the page", () => {
  for (const piece of ["x", "x.", "token-", "token=", "eyJ-", "a://", "--token ", "  x", "Bearer x"]) {
    const { subject } = card(lazy("matrix_execute", start({ text: piece.repeat(60_000) + "END$" })));
    expect(String(subject).replaceAll(/\n {2}┆ /gu, "")).toContain("END$");
  }
});

test("a call that cannot be summed up is shown as it came", () => {
  for (const tool of [{ title: "ls", rawInput: { command: "ls" } }, "text"]) expect(describe(tool)).toBe(tool);
  for (const [rawInput, wanted] of [
    [{ ServerName: "a", ToolName: "x", tool: "y", Arguments: { b: 1 } }, ['ServerName: "a"', 'ToolName: "x"', 'tool: "y"', 'Arguments: {"b":1}']],
    [{ ServerName: "a", ToolName: "x", Arguments: "{broken" }, ["a · x", 'arguments: "{broken"']],
    [{ ServerName: "a", ToolName: "x", Arguments: {}, arguments: { b: 1 } }, ["Arguments: {}", 'arguments: {"b":1}']],
    [{ ServerName: "a\nb", ToolName: "x", Arguments: {} }, ["ServerName: 2 lines, 3 characters", "│ a", "│ b"]],
    [{ ServerName: "a", ToolName: "x", Arguments: {}, Cwd: "/srv" }, ["a · x", "arguments: {}", "also in the request:", 'Cwd: "/srv"']],
  ] as const) {
    const told = describe({ title: "MCP Tool x", rawInput });
    const title = record(told) ? told["title"] : undefined;
    for (const line of wanted) expect(title).toContain(line);
  }
});

test("phone and desktop see the entire command, even when only the matching tool update carries it", () => {
  for (const rawInput of [
    {command: "echo first\n" + "x".repeat(320) + "\nEND\u200b", cwd: "/tmp"},
    {CommandLine: "echo first\nEND\u200b", Cwd: "/tmp"},
    {cmd: ["sh", "-c", "echo END\u200b"], cwd: "/tmp"},
  ]) {
    const tool = {toolCallId:"t", kind:"execute",title:"Run command?"};
    const request = (fields: unknown) => frame(2, {event:"permission_request",request_id:"r",options,tool_call:{...tool,rawInput:fields}});
    const prior = frame(1, {event:"update",update:{sessionUpdate:"tool_call", status:"in_progress", ...tool,rawInput}});
    for (const {subject} of [card(request(rawInput)),card(prior,request(undefined))]) {
      expect(subject).toContain("END⟦U+200B⟧");
      expect(subject).toContain("/tmp");
    }
  }
});

test("only an open announcement for this worker, session and call can explain a command", () => {
  const tool = { toolCallId:"x", kind:"execute", title:"Run command?" };
  const input = { command:"ls -la" };
  const update = (fields:object) => frame(2,{event:"update",update:{sessionUpdate:"tool_call_update",toolCallId:"x",...fields}});
  const open = update({...tool, sessionUpdate:"tool_call",rawInput:input});
  const child = {_cowboy:{subagent:{sessionId:"child"}}};
  const ask = (fields:object={}) => frame(3,{event:"permission_request",request_id:"r",options,tool_call:{...tool,...fields}});
  for (const last of [
    update({status:"completed"}), update({status:"failed"}), update({sessionUpdate:"tool_call"}),
    update({rawInput:"other"}), update({rawInput:null}), update({rawInput:[]}),
    frame(2,{event:"turn_ended",stop_reason:"EndTurn"}),
  ]) {
    const {subject}=card(open,last,ask());
    expect(subject).not.toContain("ls -la");
    expect(subject).toContain("command is not known");
  }
  for (const request of [ask(child),ask({rawInput:{cwd:"here"}}),ask({rawInput:"other"})]) {
    expect(card(open,request).subject).toContain("command is not known");
    expect(card(open,request).subject).not.toContain("ls -la");
  }
  const childOpen = update({...tool,sessionUpdate:"tool_call",...child,rawInput:input});
  expect(card(childOpen,ask()).subject).not.toContain("ls -la");
  expect(card(childOpen,ask(child)).subject).toContain("ls -la");
  const done = frame(2,{event:"update",update:{sessionUpdate:"cowboy_subagent",sessionId:"child",
    activity:[{kind:"tool",id:"x",status:"completed"}]}});
  expect(card(childOpen,done,ask(child)).subject).toContain("command is not known");
  expect(card(open,ask({title:"Allow network access?"})).subject).toBe("Allow network access?");
  expect(card(open,update({status:"in_progress"}),ask()).subject).toContain("announcement");
  expect(card(open,update({status:"completed"}),update({rawInput:input}),ask()).subject).not.toContain("ls -la");
});

test("judge risk before folding a command or adding its working directory", () => {
  const risk = (command:string) => card(frame(1,{event:"permission_request",request_id:"r",options,
    tool_call:{title:"Run command?",kind:"execute",rawInput:{command,cwd:"/tmp"}}})).risk;
  expect(risk("echo " + "x".repeat(90) + " production")).toBe("production");
  expect(risk("git status")).toBe("read");
  expect(risk("ls; echo other")).toBe("write");
});
