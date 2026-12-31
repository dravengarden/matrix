import { test } from "bun:test";
import { assertEquals } from "../../tools/test-assert.ts";
import {
  derive,
  isCompactionCompletionTail,
  isCompactionRequestTail,
  isCompactingTail,
  isHumanPrompt,
  latestCompactionCompletionSeq,
  latestPlan,
  linkTimeline,
  toolNameOf,
} from "./derive";
import type { Envelope } from "./protocol";

test("derive coalesces text and memoizes immutable timelines", () => {
  const timeline: Envelope[] = [
    {
      session_id: "s1",
      seq: 1,
      kind: "update",
      update: { sessionUpdate: "agent_message_chunk", content: { type: "text", text: "hel" } },
    },
    {
      session_id: "s1",
      seq: 2,
      kind: "update",
      update: { sessionUpdate: "agent_message_chunk", content: { type: "text", text: "lo" } },
    },
  ];
  const first = derive(timeline);
  const second = derive(timeline);
  if (first !== second) throw new Error("same immutable timeline should reuse derivation");
  const message = first[0];
  if (message?.kind !== "message" || message.chunks[0]?.type !== "text") {
    throw new Error("expected one message");
  }
  if (message.chunks[0].text !== "hello") throw new Error("chunks were not coalesced");
});

test("structured agent questions are not presented as tool approvals", () => {
  const timeline: Envelope[] = [{
    session_id: "s1",
    seq: 1,
    kind: "permission_request",
    request_id: "q1",
    tool_call: {
      title: "Choose how to continue",
      rawInput: {
        question: "How should I continue?",
        options: [{ Label: "Continue" }],
      },
    },
    options: [],
  }];

  const item = derive(timeline)[0];
  if (item?.kind !== "permission" || item.requestKind !== "question") {
    throw new Error("structured question should render as an answer request");
  }
});

test("clean worker exits are not transcript rows", () => {
  const items = derive([
    {
      session_id: "s1",
      seq: 1,
      kind: "lifecycle",
      status: "exited",
      detail: null,
    },
    {
      session_id: "s1",
      seq: 2,
      kind: "update",
      update: {
        sessionUpdate: "user_message_chunk",
        promptOrigin: { actor: "human", source: "composer" },
        content: { type: "text", text: "hello" },
      },
    },
  ]);
  if (items.some((item) => item.kind === "lifecycle")) {
    throw new Error("a clean exit must not paint in the conversation");
  }
  if (items.length !== 1 || items[0]?.kind !== "message") {
    throw new Error("the human prompt should remain");
  }
});

test("derive collapses equivalent crash JSON dumps onto one row", () => {
  const dump =
    'Internal error: { "message": "You\'ve hit your usage limit.", "codexErrorInfo": "usageLimitExceeded" }';
  const items = derive([
    {
      session_id: "s1",
      seq: 1,
      kind: "lifecycle",
      status: "crashed",
      detail: dump,
    },
    {
      session_id: "s1",
      seq: 2,
      kind: "lifecycle",
      status: "crashed",
      detail: "You've hit your usage limit.",
    },
  ]);
  if (items.length !== 1 || items[0]?.kind !== "lifecycle") {
    throw new Error("equivalent crash dumps should render once");
  }
  if (items[0].detail !== "You've hit your usage limit.") {
    throw new Error("the collapsed crash should keep the human sentence");
  }
});

test("derive collapses repeated terminal lifecycle projections", () => {
  const detail = "Provider personal access retired";
  const items = derive([detail, null, null].map((projectedDetail, index): Envelope => ({
    session_id: "grok-session",
    seq: index + 1,
    kind: "lifecycle",
    status: "crashed",
    detail: projectedDetail,
  })));
  if (items.length !== 1 || items[0]?.kind !== "lifecycle") {
    throw new Error("one crash projected through multiple layers should render once");
  }
  if (items[0].detail !== detail || items[0].key !== "3") {
    throw new Error("the collapsed crash should retain the latest identity");
  }
});

test("a recovered runtime keeps its diagnostic without keeping an active error", () => {
  const failed: Envelope[] = [{
    session_id: "s1",
    seq: 0,
    kind: "lifecycle",
    status: "crashed",
    detail:
      "Execution environment is unavailable; the original environment has been retained",
  }];
  const original = derive(failed)[0];
  for (const status of ["starting", "exited"] as const) {
    const item = derive([...failed, {
      session_id: "s1",
      seq: 1,
      kind: "lifecycle",
      status,
      detail: null,
    }])[0];
    if (item?.kind !== "lifecycle" || item.recovered) {
      throw new Error("an attempted start is not recovery");
    }
  }
  for (const status of ["running", "busy"] as const) {
    const timeline = linkTimeline([...failed, {
      session_id: "s1",
      seq: 1,
      kind: "lifecycle",
      status,
      detail: null,
    }], failed);
    const item = derive(timeline)[0];
    if (
      item?.kind !== "lifecycle" || !item.recovered ||
      item.detail !== failed[0]!.detail
    ) {
      throw new Error(
        "a live worker must mark the original diagnostic as recovered",
      );
    }
    if (
      item === original || original?.kind !== "lifecycle" || original.recovered
    ) {
      throw new Error(
        "recovery must update the row without mutating cached history",
      );
    }
  }
});

test("a new crash after recovery is a separate active failure", () => {
  const items = derive(([
    ["crashed", "workspace unavailable"],
    ["running", null],
    ["crashed", "workspace unavailable"],
  ] as const).map(([status, detail], seq): Envelope => ({
    session_id: "s1",
    seq,
    kind: "lifecycle",
    status,
    detail,
  })));
  if (
    items.length !== 2 || items[0]?.kind !== "lifecycle" ||
    !items[0].recovered ||
    items[1]?.kind !== "lifecycle" || items[1].recovered
  ) {
    throw new Error("a recurrent failure must not merge into a recovered row");
  }
});

test("runtime recovery never completes a failed turn or an interrupted tool", () => {
  const items = derive([
    {
      session_id: "s1",
      seq: 1,
      kind: "update",
      update: {
        sessionUpdate: "tool_call",
        toolCallId: "tool",
        title: "Pending tool",
        status: "in_progress",
      },
    },
    {
      session_id: "s1",
      seq: 2,
      kind: "turn_end",
      stop_reason: "error: Native turn failed",
    },
    {
      session_id: "s1",
      seq: 3,
      kind: "lifecycle",
      status: "crashed",
      detail: "Native turn failed",
    },
    {
      session_id: "s1",
      seq: 4,
      kind: "lifecycle",
      status: "running",
      detail: null,
    },
  ]);
  const failure = items.find((item) => item.kind === "lifecycle");
  const tool = items.find((item) => item.kind === "tool");
  if (
    failure?.kind !== "lifecycle" || !failure.turnFailure ||
    failure.recovered || tool?.kind !== "tool" || tool.status !== "interrupted"
  ) {
    throw new Error(
      "runtime health does not prove a failed turn or unfinished tool succeeded",
    );
  }
});

test("Codex compact command and completion drive the compact state", () => {
  const requested: Envelope[] = [{
    session_id: "s1",
    seq: 10,
    kind: "update",
    update: {
      sessionUpdate: "user_message_chunk",
      content: { type: "text", text: "/compact" },
    },
  }];
  if (!isCompactingTail(requested)) throw new Error("compact request should be active");
  if (!isCompactionRequestTail(requested)) {
    throw new Error("compact request should own the synthetic live-edge widget");
  }

  const compacting: Envelope[] = [...requested, {
    session_id: "s1",
    seq: 11,
    kind: "update",
    update: {
      sessionUpdate: "agent_message_chunk",
      content: { type: "text", text: "Compacting..." },
    },
  }];
  if (!isCompactingTail(compacting)) {
    throw new Error("agent compact notice should keep compact state active");
  }
  if (isCompactionRequestTail(compacting)) {
    throw new Error("agent compact notice already owns the visible widget");
  }

  const completed: Envelope[] = [...requested, {
    session_id: "s1",
    seq: 12,
    kind: "update",
    update: {
      sessionUpdate: "agent_message_chunk",
      content: {
        type: "text",
        text: "*Context compacted to fit the model's context window.*\n\n",
      },
    },
  }];
  if (isCompactingTail(completed)) throw new Error("completed compact should not stay active");
  if (!isCompactionCompletionTail(completed)) {
    throw new Error("Codex completion notice should be recognized");
  }
  if (latestCompactionCompletionSeq(completed) !== 12) {
    throw new Error("completion sequence should identify the fresh compact result");
  }
});

test("derive preserves unchanged row identities across timeline successors", () => {
  const firstTimeline: Envelope[] = [
    {
      session_id: "s1",
      seq: 1,
      kind: "update",
      update: { sessionUpdate: "agent_message_chunk", content: { type: "text", text: "stable" } },
    },
    {
      session_id: "s1",
      seq: 2,
      kind: "update",
      update: {
        sessionUpdate: "tool_call",
        toolCallId: "tool-1",
        title: "Running",
        status: "pending",
        content: { type: "text", text: "large result placeholder" },
      },
    },
  ];
  const first = derive(firstTimeline);
  const successor = linkTimeline([
    ...firstTimeline,
    {
      session_id: "s1",
      seq: 3,
      kind: "update",
      update: { sessionUpdate: "agent_message_chunk", content: { type: "text", text: "new" } },
    },
  ], firstTimeline);
  const second = derive(successor);
  if (first[0] !== second[0] || first[1] !== second[1]) {
    throw new Error("unchanged transcript rows should retain object identity");
  }
  if (second[2]?.kind !== "message") throw new Error("new row should still be derived");
});

test("derive exposes Codex read locations and formatted raw output", () => {
  const items = derive([{
    session_id: "s1",
    seq: 7,
    kind: "update",
    update: {
      sessionUpdate: "tool_call",
      toolCallId: "read-1",
      kind: "read",
      title: "Read file '/tmp/example.txt'",
      status: "completed",
      locations: [{ path: "/tmp/example.txt" }],
      rawOutput: { exit_code: 0, formatted_output: "example contents" },
    },
  }]);
  const tool = items[0];
  if (tool?.kind !== "tool") throw new Error("expected a tool row");
  if ((tool.rawInput as { path?: string }).path !== "/tmp/example.txt") {
    throw new Error("read location should become the renderer path");
  }
  const content = tool.content as { type?: string; text?: string }[];
  if (content[0]?.type !== "raw_output" || content[0].text !== "example contents") {
    throw new Error("formatted raw output should remain expandable");
  }
});

test("MCP completion preserves opaque results, input identity and truthful failure state", () => {
  const rawOutput = { result: { content: [{ type: "text", text: "permission denied" }], isError: true }, error: null };
  for (const completion of [{ rawOutput }, { content: [{ type: "tool_result", value: rawOutput }] }]) {
    const items = derive([
      { session_id: "s1", seq: 1, kind: "update", update: {
        sessionUpdate: "tool_call", toolCallId: "mcp", name: "mcp__cowboy__cowboy_read", status: "in_progress",
        rawInput: { help: "calls" },
      } },
      { session_id: "s1", seq: 2, kind: "update", update: {
        sessionUpdate: "tool_call_update", toolCallId: "mcp", status: "completed", ...completion,
      } },
    ]);
    const item = items[0];
    if (items.length !== 1 || item?.kind !== "tool") throw new Error("expected one tool");
    if (item.status !== "failed" || item.toolName !== "mcp__cowboy__cowboy_read") throw new Error("lost MCP error/identity");
    if (JSON.stringify(item.content) !== JSON.stringify([{ type: "tool_result", value: rawOutput }])) throw new Error("lost result");
    if (JSON.stringify(item.rawInput) !== '{"help":"calls"}') throw new Error("lost arguments");
  }
});

test("derive turns empty Codex HTML separators into thought sections only", () => {
  const timeline: Envelope[] = [
    {
      session_id: "s1",
      seq: 1,
      kind: "update",
      update: {
        sessionUpdate: "agent_thought_chunk",
        content: { type: "text", text: "**Inspecting setup**\n\n<!--" },
      },
    },
    {
      session_id: "s1",
      seq: 2,
      kind: "update",
      update: {
        sessionUpdate: "agent_thought_chunk",
        content: {
          type: "text",
          text: " -->\n\n<!--\n  \n-->\n\n**Keeping meaningful comments**\n\n<!-- explanation -->",
        },
      },
    },
    {
      session_id: "s1",
      seq: 3,
      kind: "update",
      update: {
        sessionUpdate: "agent_message_chunk",
        content: { type: "text", text: "Example: <!-- -->" },
      },
    },
  ];

  const [thought, message] = derive(timeline);
  if (thought?.kind !== "thought") throw new Error("expected a thought");
  if (thought.sections.length !== 3) {
    throw new Error(`expected three thought sections, got ${thought.sections.length}`);
  }
  if (thought.sections.some((section) => section.includes("<!-- -->") || section.includes("<!--\n"))) {
    throw new Error("empty thought separators should become section boundaries");
  }
  if (!thought.sections[2]?.includes("<!-- explanation -->")) {
    throw new Error("non-empty thought comments should be preserved");
  }
  if (message?.kind !== "message" || message.chunks[0]?.type !== "text") {
    throw new Error("expected an assistant message");
  }
  if (message.chunks[0].text !== "Example: <!-- -->") {
    throw new Error("normal message content should remain untouched");
  }
});

test("derive isolates user-role system-reminder echoes as agent runtime", () => {
  const items = derive([
    {
      session_id: "s1",
      seq: 1,
      kind: "update",
      update: {
        sessionUpdate: "user_message_chunk",
        content: { type: "text", text: "What broke?" },
      },
    },
    {
      session_id: "s1",
      seq: 2,
      kind: "update",
      update: {
        sessionUpdate: "agent_message_chunk",
        content: { type: "text", text: "Looking." },
      },
    },
    {
      session_id: "s1",
      seq: 3,
      kind: "update",
      update: {
        sessionUpdate: "user_message_chunk",
        content: {
          type: "text",
          text: "<system-reminder>Background task \"find\" completed (exit code: 0).</system-reminder>",
        },
      },
    },
    {
      session_id: "s1",
      seq: 4,
      kind: "update",
      update: {
        sessionUpdate: "agent_thought_chunk",
        content: { type: "text", text: "The find finished." },
      },
    },
    {
      session_id: "s1",
      seq: 5,
      kind: "update",
      update: {
        sessionUpdate: "agent_message_chunk",
        content: { type: "text", text: "The search finished." },
      },
    },
  ]);
  if (items.length !== 5) {
    throw new Error(`expected five visible items, got ${items.length}`);
  }
  const injected = items.find((item) => item.key === "3");
  if (injected?.kind !== "message" || injected.role !== "user") {
    throw new Error("runtime injection should remain a user-role timeline row");
  }
  if (isHumanPrompt(injected.origin) || injected.origin?.actor !== "agent") {
    throw new Error("runtime injection must not count as a human prompt");
  }
  const human = items.find((item) => item.key === "1");
  if (human?.kind !== "message" || !isHumanPrompt(human.origin)) {
    throw new Error("the real user prompt should stay human");
  }
});

test("derive strips cowboy-att tokens from user text so Markdown cannot paint a dead image", () => {
  const items = derive([
    {
      session_id: "s1",
      seq: 1,
      kind: "update",
      update: {
        sessionUpdate: "user_message_chunk",
        promptOrigin: { actor: "human", source: "composer" },
        content: {
          type: "text",
          text: "i\n![shot](cowboy-att:att-1)\n",
        },
      },
    },
    {
      session_id: "s1",
      seq: 2,
      kind: "update",
      update: {
        sessionUpdate: "user_message_chunk",
        promptOrigin: { actor: "human", source: "composer" },
        content: { type: "image", data: "c2hvdA==", mimeType: "image/png" },
      },
    },
  ]);
  const user = items.find((item) => item.kind === "message" && item.role === "user");
  if (user?.kind !== "message") throw new Error("expected a user message");
  const text = user.chunks.find((chunk) => chunk.type === "text");
  const image = user.chunks.find((chunk) => chunk.type === "image");
  if (text?.type !== "text" || text.text.includes("cowboy-att:")) {
    throw new Error(`text chunk still contains a placement token: ${JSON.stringify(text)}`);
  }
  if (image?.type !== "image") throw new Error("image chunk should remain");
});

test("derive keeps the originating cmid on a coalesced user prompt", () => {
  const items = derive([
    {
      session_id: "s1",
      seq: 1,
      cmid: "c1",
      kind: "update",
      update: {
        sessionUpdate: "user_message_chunk",
        promptOrigin: { actor: "human", source: "composer" },
        content: { type: "image", url: "/api/artifacts/a.jpg" },
      },
    },
    {
      session_id: "s1",
      seq: 2,
      kind: "update",
      update: {
        sessionUpdate: "user_message_chunk",
        promptOrigin: { actor: "human", source: "composer" },
        content: { type: "text", text: "caption" },
      },
    },
  ]);
  const user = items.find((item) => item.kind === "message" && item.role === "user");
  if (user?.kind !== "message" || user.cmid !== "c1") {
    throw new Error(`expected coalesced user cmid c1, got ${JSON.stringify(user)}`);
  }
});

test("derive hides a Grok prompt echo after an unrendered lifecycle", () => {
  const items = derive([
    {
      session_id: "s1",
      seq: 1,
      kind: "update",
      update: {
        sessionUpdate: "user_message_chunk",
        promptOrigin: { actor: "human", source: "composer" },
        content: { type: "image", url: "blob:one" },
      },
    },
    {
      session_id: "s1",
      seq: 2,
      kind: "update",
      update: {
        sessionUpdate: "user_message_chunk",
        promptOrigin: { actor: "human", source: "composer" },
        content: { type: "text", text: "why two messages?" },
      },
    },
    {
      session_id: "s1",
      seq: 3,
      kind: "lifecycle",
      status: "busy",
      detail: null,
    },
    {
      session_id: "s1",
      seq: 4,
      kind: "update",
      update: {
        sessionUpdate: "user_message_chunk",
        content: { type: "image", url: "blob:one" },
      },
    },
    {
      session_id: "s1",
      seq: 5,
      kind: "update",
      update: {
        sessionUpdate: "user_message_chunk",
        content: { type: "text", text: "why two messages?" },
      },
    },
    {
      session_id: "s1",
      seq: 6,
      kind: "update",
      update: {
        sessionUpdate: "agent_thought_chunk",
        content: { type: "text", text: "Looking." },
      },
    },
  ]);
  const users = items.filter((item) => item.kind === "message" && item.role === "user");
  if (users.length !== 1) {
    throw new Error(`expected one user bubble, got ${users.length}`);
  }
  const user = users[0];
  if (user?.kind !== "message" || user.chunks.length !== 2) {
    throw new Error("the Cowboy echo should keep both image and text chunks");
  }
  if (user.chunks[1]?.type !== "text" || user.chunks[1].text !== "why two messages?") {
    throw new Error("the visible bubble should keep the original text once");
  }
});

test("derive hides an image replay whose bytes were externalized to an artifact URL", () => {
  const items = derive([
    {
      session_id: "s1",
      seq: 1,
      cmid: "c1",
      kind: "update",
      update: {
        sessionUpdate: "user_message_chunk",
        promptOrigin: { actor: "human", source: "composer" },
        content: { type: "image", url: "/api/artifacts/shot.jpg" },
      },
    },
    {
      session_id: "s1",
      seq: 2,
      kind: "lifecycle",
      status: "busy",
      detail: null,
    },
    {
      session_id: "s1",
      seq: 3,
      kind: "update",
      update: {
        sessionUpdate: "user_message_chunk",
        content: { type: "image", data: "c2hvdA==", mimeType: "image/jpeg" },
      },
    },
  ]);
  const users = items.filter((item) => item.kind === "message" && item.role === "user");
  if (users.length !== 1) {
    throw new Error(`expected one user bubble, got ${users.length}`);
  }
  const user = users[0];
  if (user?.kind !== "message" || user.cmid !== "c1") {
    throw new Error("the Cowboy artifact echo must remain the only bubble");
  }
  if (user.chunks.length !== 1 || user.chunks[0]?.type !== "image") {
    throw new Error("the replay data URI must not append a second image");
  }
  if (user.chunks[0].src !== "/api/artifacts/shot.jpg") {
    throw new Error("the visible image should keep the live artifact URL");
  }
});

test("a second human prompt still becomes its own bubble", () => {
  const items = derive([
    {
      session_id: "s1",
      seq: 1,
      kind: "update",
      update: {
        sessionUpdate: "user_message_chunk",
        promptOrigin: { actor: "human", source: "composer" },
        content: { type: "text", text: "first" },
      },
    },
    {
      session_id: "s1",
      seq: 2,
      kind: "update",
      update: {
        sessionUpdate: "agent_message_chunk",
        content: { type: "text", text: "ok" },
      },
    },
    {
      session_id: "s1",
      seq: 3,
      kind: "update",
      update: {
        sessionUpdate: "user_message_chunk",
        promptOrigin: { actor: "human", source: "composer" },
        content: { type: "text", text: "second" },
      },
    },
  ]);
  const users = items.filter((item) => item.kind === "message" && item.role === "user");
  if (users.length !== 2) {
    throw new Error(`expected two human bubbles, got ${users.length}`);
  }
});

test("conversation clear retires the old plan and permits a fresh plan", () => {
  const plan = (seq: number, content: string): Envelope => ({
    session_id: "s1", seq, kind: "update",
    update: { sessionUpdate: "plan", entries: [{ content, priority: "medium", status: "in_progress" }] },
  });
  const boundary: Envelope = { session_id: "s1", seq: 2, kind: "update", update: { sessionUpdate: "context_cleared", at: 123 } };
  assertEquals(latestPlan([plan(1, "old task"), boundary]), null);
  assertEquals(latestPlan([plan(1, "old task"), boundary, plan(3, "fresh task")])?.entries[0]?.content, "fresh task");
});

test("runtime prompt echoes do not retire the current plan", () => {
  const plan = latestPlan([
    {
      session_id: "s1",
      seq: 1,
      kind: "update",
      update: {
        sessionUpdate: "plan",
        entries: [{ content: "Keep working", status: "in_progress" }],
      },
    },
    {
      session_id: "s1",
      seq: 2,
      kind: "update",
      update: {
        sessionUpdate: "user_message_chunk",
        content: { type: "text", text: "<system-reminder>task done</system-reminder>" },
      },
    },
  ]);
  if (!plan || plan.supersededByUserTurn) {
    throw new Error("a runtime injection must not count as a new user turn");
  }
});

function agentChunk(seq: number, text: string): Envelope {
  return {
    session_id: "s1",
    seq,
    kind: "update",
    update: { sessionUpdate: "agent_message_chunk", content: { type: "text", text } },
  };
}

function assistantTexts(items: ReturnType<typeof derive>): string[] {
  return items.filter((item) => item.kind === "message" && item.role === "assistant")
    .map((item) =>
      item.kind === "message"
        ? item.chunks.map((chunk) => chunk.type === "text" ? chunk.text : "").join("")
        : ""
    );
}

test("an unpainted status edge does not break a streamed message in two", () => {
  for (const status of ["starting", "running", "busy", "exited"] as const) {
    const texts = assistantTexts(derive([
      agentChunk(1, "`canc"),
      { session_id: "s1", seq: 2, kind: "lifecycle", status, detail: null },
      agentChunk(3, "elSchedule`"),
    ]));
    if (texts.length !== 1 || texts[0] !== "`cancelSchedule`") {
      throw new Error(`${status} split one message into ${JSON.stringify(texts)}`);
    }
  }
});

test("resolving a permission does not break the message that follows its card", () => {
  const texts = assistantTexts(derive([
    { session_id: "s1", seq: 1, kind: "permission_request", request_id: "r1", tool_call: {}, options: [] },
    { session_id: "s1", seq: 2, kind: "permission_resolved", request_id: "r1", option_id: "allow" },
    agentChunk(3, "run"),
    { session_id: "s1", seq: 4, kind: "permission_resolved", request_id: "r1", option_id: "allow" },
    agentChunk(5, "ning"),
  ]));
  if (texts.length !== 1 || texts[0] !== "running") {
    throw new Error(`expected one bubble, got ${JSON.stringify(texts)}`);
  }
});

test("a question stops asking when its turn or its worker is gone", () => {
  const ask = (seq: number, id: string, subagent?: string): Envelope => ({
    session_id: "s1",
    seq,
    kind: "permission_request",
    request_id: id,
    tool_call: subagent ? { _cowboy: { subagent: { sessionId: "a1", title: subagent } } } : {},
    options: [],
  });
  const open = (timeline: Envelope[]): string[] => derive(timeline)
    .flatMap((item) => item.kind === "permission" && !item.resolved ? [item.key] : []);
  const stopped: Envelope = { session_id: "s1", seq: 2, kind: "turn_end", stop_reason: "cancelled" };

  assertEquals(open([ask(1, "r1")]), ["1"]);
  assertEquals(open([ask(1, "r1"), stopped]), []);
  assertEquals(open([ask(1, "r1", "Helper"), stopped]), ["1"]);
  assertEquals(open([ask(1, "r1"), { session_id: "s1", seq: 2, kind: "lifecycle", status: "exited", detail: null }]), []);
  assertEquals(open([ask(1, "r1"), ask(2, "r1")]), ["2"]);

  const late = derive([ask(1, "r1"), stopped, { session_id: "s1", seq: 3, kind: "permission_resolved", request_id: "r1", option_id: "allow" }]);
  assertEquals(late.find((item) => item.kind === "permission")?.chosen, "allow");
});

test("a visible boundary still separates two messages", () => {
  const boundaries: Envelope[][] = [
    [{ session_id: "s1", seq: 2, kind: "turn_end", stop_reason: "end_turn" }],
    [{ session_id: "s1", seq: 2, kind: "lifecycle", status: "crashed", detail: null }],
    [{ session_id: "s1", seq: 2, kind: "lifecycle", status: "interrupted", detail: null }],
    [{
      session_id: "s1",
      seq: 2,
      kind: "permission_request",
      request_id: "r1",
      tool_call: {},
      options: [],
    }],
  ];
  for (const boundary of boundaries) {
    const texts = assistantTexts(derive([
      agentChunk(1, "first"),
      ...boundary,
      agentChunk(3, "second"),
    ]));
    if (texts.length !== 2 || texts[0] !== "first" || texts[1] !== "second") {
      throw new Error(
        `${boundary[0]?.kind} must keep two bubbles, got ${JSON.stringify(texts)}`,
      );
    }
  }
});

test("a sent file is its own chunk, not a paperclip glued to the prompt", () => {
  const items = derive([
    {
      session_id: "s1",
      seq: 1,
      kind: "update",
      update: {
        sessionUpdate: "user_message_chunk",
        promptOrigin: { actor: "human", source: "composer" },
        content: {
          type: "resource",
          resource: {
            uri: "attachment:///2026%20Product%20Release%20Slides.pdf",
            blob: "JVBERi0=",
            mimeType: "application/pdf",
          },
        },
      },
    },
    {
      session_id: "s1",
      seq: 2,
      kind: "update",
      update: {
        sessionUpdate: "user_message_chunk",
        promptOrigin: { actor: "human", source: "composer" },
        content: { type: "text", text: "summarize this" },
      },
    },
  ]);
  const message = items[0];
  if (items.length !== 1 || message?.kind !== "message") {
    throw new Error("the file and its prompt should be one user message");
  }
  const [file, text] = message.chunks;
  if (
    file?.type !== "file" || file.name !== "2026 Product Release Slides.pdf" ||
    file.mimeType !== "application/pdf"
  ) {
    throw new Error(`expected a file chunk, got ${JSON.stringify(file)}`);
  }
  if (text?.type !== "text" || text.text !== "summarize this") {
    throw new Error("the prompt text must stay separate from the file");
  }
});

test("consecutive submissions have distinct identities even without agent output between them", () => {
  const events: Envelope[] = ["first", "second", "third"].map((cmid, i) => ({
    session_id: "s1", seq: i + 1, kind: "update", cmid,
    update: {
      sessionUpdate: "user_message_chunk",
      promptOrigin: { actor: "human", source: "composer" },
      content: { type: "text", text: "same text" },
    },
  }));
  const messages = derive(events).filter((item) => item.kind === "message");
  if (messages.length !== 3 || messages.some((message, i) => message.cmid !== events[i]?.cmid)) {
    throw new Error("independent sends must not merge or match by text");
  }
});

test("unrenderable first block keeps its identity across status frames and image continuation", () => {
  const events: Envelope[] = [
    { session_id: "s1", seq: 1, kind: "update", cmid: "previous",
      update: { sessionUpdate: "user_message_chunk", promptOrigin: { actor: "human", source: "composer" }, content: { type: "image", url: "/api/artifacts/previous.png" } } },
    { session_id: "s1", seq: 2, kind: "update", cmid: "new",
      update: { sessionUpdate: "user_message_chunk", content: { type: "image" } } },
    { session_id: "s1", seq: 3, kind: "lifecycle", status: "busy", detail: null },
    { session_id: "s1", seq: 4, kind: "update",
      update: { sessionUpdate: "user_message_chunk", promptOrigin: { actor: "human", source: "composer" }, content: { type: "image", url: "/api/artifacts/new.png" } } },
    { session_id: "s1", seq: 5, kind: "update",
      update: { sessionUpdate: "user_message_chunk", promptOrigin: { actor: "human", source: "composer" }, content: { type: "text", text: "new caption" } } },
  ];
  for (let length = 1; length <= events.length; length++) {
    const messages = derive(events.slice(0, length)).filter((item) => item.kind === "message");
    if (messages[0]?.cmid !== "previous" || messages[0].chunks.length !== 1) {
      throw new Error("earlier image must remain unchanged throughout submission");
    }
    if (length >= 4 && messages[1]?.cmid !== "new") {
      throw new Error("renderable continuation must inherit the exact submission identity");
    }
  }
});

test("a verified handoff echo hides its digest and renders both images in one owner bubble", () => {
  const cmid = "context-first-prompt";
  const blocks = [
    { type: "text", text: "<system-reminder>\nLinked Matrix sessions: []\nHandoff digest\n</system-reminder>" },
    { type: "image", mimeType: "image/png", url: "/api/artifacts/first.png" },
    { type: "text", text: "First question" },
    { type: "image", mimeType: "image/jpeg", url: "/api/artifacts/second.jpg" },
    { type: "text", text: "Second question" },
  ];
  const events: Envelope[] = [
    { session_id: "target", seq: 1, kind: "lifecycle", status: "starting", detail: null },
    { session_id: "target", seq: 2, kind: "lifecycle", status: "running", detail: null },
    { session_id: "target", seq: 3, kind: "lifecycle", status: "busy", detail: null },
    ...blocks.map((content, index): Envelope => ({
      session_id: "target",
      seq: index + 4,
      kind: "update",
      ...(index === 0 ? { cmid } : {}),
      update: {
        sessionUpdate: "user_message_chunk",
        promptOrigin: { actor: "human", source: "composer" },
        content,
      },
    })),
  ];
  const messages = derive(events).filter((item) => item.kind === "message");
  assertEquals(messages.length, 1);
  const message = messages[0];
  if (!message || !isHumanPrompt(message.origin)) throw new Error("expected the owner prompt");
  assertEquals(message.cmid, cmid);
  assertEquals(message.chunks, [
    { type: "image", src: "/api/artifacts/first.png" },
    { type: "text", text: "First question" },
    { type: "image", src: "/api/artifacts/second.jpg" },
    { type: "text", text: "Second question" },
  ]);
});

test("typed compaction updates drive the compact state and keep the summary", () => {
  const update = (seq: number, body: Record<string, unknown>): Envelope => ({
    session_id: "s1",
    seq,
    kind: "update",
    update: { sessionUpdate: "compaction_update", compactionId: "c-1", ...body },
  });
  const summary = (seq: number, text: string): Envelope => ({
    session_id: "s1",
    seq,
    kind: "update",
    update: {
      sessionUpdate: "compaction_summary_chunk",
      compactionId: "c-1",
      content: { type: "text", text },
    },
  });
  // A summary chunk may arrive before the compaction's first lifecycle update.
  const started = [summary(20, "Kept "), update(21, { status: "in_progress" })];
  if (!isCompactingTail(started)) throw new Error("typed compaction should be active");
  const completed = [...started, summary(22, "context."), update(23, { status: "completed" })];
  if (isCompactingTail(completed)) throw new Error("completed compaction should not be active");
  if (!isCompactionCompletionTail(completed)) throw new Error("typed completion should be the tail");
  assertEquals(latestCompactionCompletionSeq(completed), 23);
  const items = derive(completed);
  assertEquals(items.length, 1);
  const item = items[0];
  if (item?.kind !== "compaction") throw new Error("expected one compaction row");
  assertEquals([item.status, item.summary, item.key], ["completed", "Kept context.", "20"]);

  const failed = derive([update(30, {}), update(31, { status: "failed", error: "overloaded" })]);
  assertEquals(failed.map((row) => row.kind === "compaction" ? [row.status, row.error] : null), [[
    "failed",
    "overloaded",
  ]]);
});

test("an unfinished typed compaction settles with its turn", () => {
  const timeline: Envelope[] = [
    {
      session_id: "s1",
      seq: 1,
      kind: "update",
      update: { sessionUpdate: "compaction_update", compactionId: "c-1", status: "in_progress" },
    },
    { session_id: "s1", seq: 2, kind: "turn_end", stop_reason: "cancelled" },
  ];
  const item = derive(timeline)[0];
  if (item?.kind !== "compaction") throw new Error("expected compaction row");
  assertEquals(item.status, "cancelled");
});

test("notices render as advisory rows and end the current message", () => {
  const timeline: Envelope[] = [
    {
      session_id: "s1",
      seq: 1,
      kind: "update",
      update: { sessionUpdate: "agent_message_chunk", content: { type: "text", text: "a" } },
    },
    {
      session_id: "s1",
      seq: 2,
      kind: "update",
      update: {
        sessionUpdate: "notice",
        severity: "warning",
        title: "Model fallback",
        description: "Using a smaller model.",
      },
    },
    {
      session_id: "s1",
      seq: 3,
      kind: "update",
      update: { sessionUpdate: "agent_message_chunk", content: { type: "text", text: "b" } },
    },
    {
      session_id: "s1",
      seq: 4,
      kind: "update",
      update: { sessionUpdate: "notice", severity: "info", title: "   " },
    },
  ];
  const items = derive(timeline);
  assertEquals(items.map((item) => item.kind), ["message", "notice", "message"]);
  const notice = items[1];
  if (notice?.kind !== "notice") throw new Error("expected notice");
  assertEquals([notice.severity, notice.title, notice.description], [
    "warning",
    "Model fallback",
    "Using a smaller model.",
  ]);
});

test("the standard ACP tool name wins over provider _meta names", () => {
  assertEquals(
    toolNameOf({ sessionUpdate: "tool_call", name: "Bash", _meta: { claudeCode: { toolName: "Other" } } }),
    "Bash",
  );
  assertEquals(toolNameOf({ sessionUpdate: "tool_call", _meta: { claudeCode: { toolName: "Read" } } }), "Read");
  // A blank standard name says nothing; the provider name still applies.
  assertEquals(toolNameOf({ sessionUpdate: "tool_call", name: " ", _meta: { codex: { toolName: "shell" } } }), "shell");
  assertEquals(toolNameOf({ sessionUpdate: "tool_call", name: null }), "");

  const items = derive([
    { session_id: "s1", seq: 1, kind: "update", update: {
      sessionUpdate: "tool_call", toolCallId: "t", status: "pending", _meta: { claudeCode: { toolName: "Guess" } },
    } },
    { session_id: "s1", seq: 2, kind: "update", update: {
      sessionUpdate: "tool_call_update", toolCallId: "t", name: "Edit", status: "in_progress",
    } },
    { session_id: "s1", seq: 3, kind: "update", update: {
      sessionUpdate: "tool_call_update", toolCallId: "t", status: "completed", _meta: { claudeCode: { toolName: "Late" } },
    } },
  ]);
  const tool = items[0];
  if (tool?.kind !== "tool") throw new Error("expected one tool");
  // The update's standard name corrects the first guess; a later _meta name does not undo it.
  assertEquals(tool.toolName, "Edit");
});

test("an Antigravity command shows its streamed output, then the result the proxy attached", () => {
  const text = (value: string) => [{ type: "content", content: { type: "text", text: value } }];
  const timeline: Envelope[] = [
    {
      session_id: "s1",
      seq: 1,
      kind: "update",
      update: {
        sessionUpdate: "tool_call",
        toolCallId: "c1",
        name: "Run",
        kind: "execute",
        title: "make",
        status: "in_progress",
        rawInput: { command: "make", description: "Build" },
      },
    },
    {
      session_id: "s1",
      seq: 2,
      kind: "update",
      update: { sessionUpdate: "tool_call_update", toolCallId: "c1", status: "in_progress", content: text("building") },
    },
  ];
  const running = derive(timeline)[0];
  if (running?.kind !== "tool") throw new Error("expected tool row");
  assertEquals([running.status, running.content], ["in_progress", text("building")]);
  // agy's own terminal update repeats the input; the proxy put the answer on it.
  const finished: Envelope[] = [...timeline, {
    session_id: "s1",
    seq: 3,
    kind: "update",
    update: {
      sessionUpdate: "tool_call_update",
      toolCallId: "c1",
      name: "Run",
      kind: "execute",
      status: "failed",
      rawInput: { command: "make", description: "Build" },
      content: text("Exit code: 2\nbuilding\nerror"),
    },
  }];
  const done = derive(finished)[0];
  if (done?.kind !== "tool") throw new Error("expected tool row");
  assertEquals([done.status, done.title, done.content], ["failed", "make", text("Exit code: 2\nbuilding\nerror")]);
});

test("terminal rows collapse into real tools in either order, retaining standalone terminals", () => {
  const terminal = {
    sessionUpdate: "tool_call",
    toolCallId: "acp-terminal:call",
    title: "Agent terminal",
  };
  const real = { sessionUpdate: "tool_call", toolCallId: "call", title: "printf hi" };
  const standalone = {
    sessionUpdate: "tool_call",
    toolCallId: "acp-terminal:other",
    title: "Agent terminal",
  };
  for (const updates of [
    [terminal, real, standalone],
    [real, terminal, standalone],
  ]) {
    const timeline: Envelope[] = updates.map((update, index) => ({
      kind: "update",
      session_id: "s",
      seq: index + 1,
      update,
    }));
    assertEquals(
      derive(timeline).map((row) => (row.kind === "tool" ? row.id : row.kind)),
      ["call", "acp-terminal:other"],
    );
  }
});

test("explicit terminal references collapse early rows without replacing the tool result", () => {
  const timeline: Envelope[] = [
    {
      kind: "update", session_id: "s", seq: 1,
      update: { sessionUpdate: "tool_call", toolCallId: "acp-terminal:terminal", title: "Agent terminal", status: "completed" },
    },
    {
      kind: "update", session_id: "s", seq: 2,
      update: { sessionUpdate: "tool_call", toolCallId: "call", title: "printf hi", status: "in_progress",
        content: [{ type: "terminal", terminalId: "terminal" }] },
    },
    {
      kind: "update", session_id: "s", seq: 3,
      update: { sessionUpdate: "tool_call_update", toolCallId: "call", content: [{ type: "content", content: { type: "text", text: "hi" } }] },
    },
  ];
  const rows = derive(timeline);
  assertEquals(rows.length, 1);
  const row = rows[0];
  if (row?.kind !== "tool") throw new Error("expected tool");
  assertEquals(row.id, "call");
  assertEquals(row.status, "in_progress");
  assertEquals(row.content, [{ type: "content", content: { type: "text", text: "hi" } }]);
});

test("plan supersession survives a later turn end until replaced", () => {
  const plan: Envelope = { session_id: "s", seq: 1, kind: "update",
    update: { sessionUpdate: "plan", entries: [{ content: "Work", status: "in_progress" }] } };
  const prompt: Envelope = { session_id: "s", seq: 3, kind: "update",
    update: { sessionUpdate: "user_message_chunk", content: { type: "text", text: "Next" } } };
  const end: Envelope = { session_id: "s", seq: 2, kind: "turn_end", stop_reason: "end_turn" };
  assertEquals(latestPlan([plan, end, prompt])?.supersededTurnEnded, false);
  assertEquals(latestPlan([plan, end, prompt, { ...end, seq: 4 }])?.supersededTurnEnded, true);
  const fresh = latestPlan([plan, prompt, { ...end, seq: 4 }, { ...plan, seq: 5 }]);
  assertEquals(fresh?.seq, 5);
  assertEquals(fresh?.supersededTurnEnded, false);
});
