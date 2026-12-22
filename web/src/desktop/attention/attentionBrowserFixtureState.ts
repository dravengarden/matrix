import { receiveCallApproval } from "../../callApproval";
import type { Envelope, Inbound, SessionMeta } from "../../protocol";
import { rt, setInteractiveState } from "../../store/state";
import "../../store";

function session(id: string, parent?: string): SessionMeta {
  return {
    id,
    title: id,
    provider: "codex",
    cwd: "/fixture",
    status: "busy",
    ...(parent ? { parent_session_id: parent } : {}),
    attention: { approvals: 1, questions: 0 },
  };
}

function request(sessionId: string, command: string): Envelope {
  return {
    session_id: sessionId,
    seq: 1,
    kind: "permission_request",
    request_id: "req",
    tool_call: { title: command, rawInput: { command } },
    options: [
      { optionId: "allow", name: "Allow once", kind: "allow_once" },
      { optionId: "always", name: "Always", kind: "allow_always" },
      { optionId: "reject", name: "No", kind: "reject_once" },
    ],
  };
}

const FORM = {
  mode: "form",
  message: "Choose the database and checks before continuing.",
  requestedSchema: {
    type: "object",
    properties: {
      database: {
        type: "string",
        title: "Database",
        oneOf: [
          { const: "local", title: "Local" },
          { const: "remote", title: "Remote" },
        ],
      },
      checks: {
        type: "array",
        title: "Checks",
        items: {
          anyOf: [
            { const: "types", title: "Types" },
            { const: "tests", title: "Tests" },
          ],
        },
      },
      note: {
        type: "string",
        title: "Other",
        description: "Add a note",
        _meta: { codex: { role: "user_note", questionId: "database" } },
      },
    },
    required: ["database", "checks"],
  },
};

export function formRequest(sessionId: string, seq: number): Envelope {
  return {
    session_id: sessionId,
    seq,
    kind: "permission_request",
    request_id: "form",
    tool_call: { title: "Choose the database and checks", _cowboy: { elicitation: FORM } },
    options: [
      { optionId: "accept", name: "Submit", kind: "allow_once" },
      { optionId: "decline", name: "Decline", kind: "reject_once" },
    ],
  };
}

/** This fixture runs only in an isolated browser context. Pin all requests
 * in memory; the fake socket records answer envelopes without sending them. */
export function attentionBrowserFixtureState() {
  const original = {
    state: rt.state,
    presented: rt.presentedState,
    abandoned: rt.productSessionAbandoned,
    socket: rt.socket,
    ready: rt.socketReady,
    fetch: globalThis.fetch,
  };
  const answers: Inbound[] = [];
  const callDecisions: unknown[] = [];
  globalThis.fetch = (async (input, init) => {
    if (String(input) === "/api/sessions/worker/calls/approval") {
      callDecisions.push(JSON.parse(String(init?.body)));
      return new Response(null, { status: 204 });
    }
    if (String(input) === "/api/sessions/main/watches")
      return Response.json({ watches: [], child_inputs: [] });
    return original.fetch(input, init);
  }) as typeof fetch;
  const main = session("main");
  const child = session("child", "main");
  const worker = session("worker", "main");
  rt.productSessionAbandoned = true;
  rt.socketReady = true;
  rt.socket = {
    readyState: WebSocket.OPEN,
    send: (payload: string) => {
      answers.push(JSON.parse(payload) as Inbound);
    },
  } as WebSocket;
  const install = (sessions: SessionMeta[], timelines: Map<string, Envelope[]>) => {
    setInteractiveState({
      ...rt.state,
      connected: true,
      sessionsLoaded: true,
      sessionsSource: "live",
      sessions,
      sessionsById: new Map(sessions.map((row) => [row.id, row])),
      timelines,
      hydrated: new Set(sessions.map((row) => row.id)),
      transcriptSources: new Map(
        sessions.map((row) => [row.id, { source: "live", syncedAt: Date.now() }]),
      ),
    });
  };
  install([main], new Map([[main.id, [request(main.id, "git status --short")]]]));
  return {
    answers,
    callDecisions,
    callApproval: (revision = 2) =>
      receiveCallApproval("worker", {
        schema: 1,
        caller: "codex",
        reason: "calls_disabled",
        requests: 1,
        agents: ["claude-code"],
        items: [{ agent: "claude-code", purpose: "review", summary: "Review fixture" }],
        request_ids: [`call-${revision - 1}`],
        prompt_revision: revision,
        ttl_ms: 20_000,
      }),
    workerStatus: (status: SessionMeta["status"]) =>
      install(
        rt.state.sessions.map((row) => (row.id === "worker" ? { ...row, status } : row)),
        rt.state.timelines,
      ),
    addQuestion: (requestId = "question", seq = 3) => {
      const sessions = rt.state.sessions.map((row) =>
        row.id === "child" ? { ...row, attention: { approvals: 0, questions: 1 } } : row,
      );
      const timelines = new Map(rt.state.timelines);
      timelines.set("child", [
        ...(timelines.get("child") ?? []),
        {
          session_id: "child",
          seq,
          kind: "permission_request",
          request_id: requestId,
          tool_call: {
            title: "Choose the fixture option",
            rawInput: { question: "Choose", options: ["Local", "Remote"] },
          },
          options: [
            { optionId: "local", name: "Local", kind: "allow_once" },
            { optionId: "remote", name: "Remote", kind: "allow_once" },
          ],
        },
      ]);
      install(sessions, timelines);
    },
    addChildForm: () => {
      const sessions = rt.state.sessions.map((row) =>
        row.id === "child" ? { ...row, attention: { approvals: 0, questions: 1 } } : row,
      );
      const timelines = new Map(rt.state.timelines);
      timelines.set("child", [...(timelines.get("child") ?? []), formRequest("child", 7)]);
      install(sessions, timelines);
    },
    mainForm: () => {
      receiveCallApproval("worker", null);
      install(
        [{ ...main, attention: { approvals: 0, questions: 1 } }],
        new Map([["main", [formRequest("main", 9)]]]),
      );
    },
    addForeign: () =>
      install(
        [main, child, worker],
        new Map([
          [main.id, [request(main.id, "git status --short")]],
          [child.id, [request(child.id, "deploy prod")]],
          [worker.id, [request(worker.id, "ls -la")]],
        ]),
      ),
    resolve: (id: string, option: string, requestId = "req", seq = 2) => {
      const sessions = rt.state.sessions.map((row) =>
        row.id === id ? { ...row, attention: { approvals: 0, questions: 0 } } : row,
      );
      const timelines = new Map(rt.state.timelines);
      timelines.set(id, [
        ...(timelines.get(id) ?? []),
        {
          session_id: id,
          seq,
          kind: "permission_resolved",
          request_id: requestId,
          option_id: option,
        },
      ]);
      install(sessions, timelines);
    },
    dispose: () => {
      receiveCallApproval("worker", null);
      globalThis.fetch = original.fetch;
      rt.productSessionAbandoned = original.abandoned;
      rt.socketReady = original.ready;
      rt.socket = original.socket;
      rt.state = original.state;
      rt.presentedState = original.presented;
    },
  };
}
