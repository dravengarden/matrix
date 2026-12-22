import type { MockMatrixServer } from "../../../storybook/src/runtime/mockMatrixServer";
import type { Controls } from "./contract";
import type { Event as ProtocolEvent, SessionMeta } from "../../../web/src/protocol";

const SENTENCES = [
  "The reader keeps its place while new output arrives below it.",
  "Each check ran on the exact commit that will be released.",
  "The queue drains in order, and a held prompt stays where it was typed.",
  "Two of the three failures came from the same stale cache entry.",
  "Nothing in the change touches the wire format or the stored sessions.",
];

function sentence(index: number): string {
  return SENTENCES[index % SENTENCES.length] ?? "";
}

function update(value: Record<string, unknown>): ProtocolEvent {
  return { kind: "update", update: value } as unknown as ProtocolEvent;
}

function agentText(text: string): ProtocolEvent {
  return update({ sessionUpdate: "agent_message_chunk", content: { type: "text", text } });
}

/** Enough turns that the open session scrolls on every device. */
export function seedLongTranscript(server: MockMatrixServer, sessionId: string): void {
  for (let turn = 1; turn <= 8; turn += 1) {
    const say = (event: ProtocolEvent): void => void server["appendEvent"](sessionId, event);
    say(
      update({
        sessionUpdate: "user_message_chunk",
        content: { type: "text", text: `Step ${turn}: check the next part of the change.` },
      }),
    );
    say(
      update({
        sessionUpdate: "tool_call",
        toolCallId: `tc-seed-${turn}`,
        title: `rg -n "step ${turn}" web/src`,
        name: "Bash",
        kind: "execute",
        status: "completed",
        rawInput: { command: `rg -n "step ${turn}" web/src` },
        rawOutput: { stdout: `web/src/step.ts:${turn}: ok`, exitCode: 0, duration_ms: 420 },
      }),
    );
    say(
      agentText(
        [
          `Step ${turn} is done. ${sentence(turn)}`,
          "",
          `- ${sentence(turn + 1)}`,
          `- ${sentence(turn + 2)}`,
        ].join("\n"),
      ),
    );
    say({ kind: "turn_end", stop_reason: "end_turn" } as ProtocolEvent);
  }
}

/** More sessions than the demo scenario has, in several states. */
export function seedSessions(server: MockMatrixServer, now: number): void {
  const { state } = server as unknown as {
    state: {
      sessions: SessionMeta[];
      order: string[];
      folders: { placement: Record<string, string> };
      timelines: Map<string, unknown[]>;
      configOptions: Map<string, unknown[]>;
    };
  };
  const base = state.sessions.find((session) => session.id === "sess-live-review");
  if (base === undefined) return;
  const titles = ["Release notes", "Theme contrast", "Provider catalog", "Session recovery"];
  titles.forEach((title, index) => {
    const id = `sess-visual-${index + 1}`;
    state.sessions.push({
      ...base,
      id,
      title,
      status: "running",
      created_at_ms: now - (index + 1) * 3_600_000,
    });
    state.order.push(id);
    state.folders.placement[id] = "fld-fleet";
    state.timelines.set(id, []);
    state.configOptions.set(id, state.configOptions.get(base.id) ?? []);
  });
}

export function createControls(server: MockMatrixServer): Controls {
  const open = (): string => server.reviewSessionId() ?? "";
  return {
    disconnect: () => server.setConnection("offline"),
    connect: () => server.setConnection("online"),
    approval: () => server.injectApproval(),
    question: () => {
      const id = open();
      server["updateSession"](id, { status: "busy", attention: { approvals: 0, questions: 1 } });
      server["appendEvent"](id, {
        kind: "permission_request",
        request_id: "question-visual",
        tool_call: {
          title: "Which environment should the preview use?",
          _cowboy: {
            elicitation: {
              mode: "form",
              message: "Which environment should the preview use?",
              requestedSchema: {
                type: "object",
                properties: {
                  target: { type: "string", title: "Environment", enum: ["Staging", "Local"] },
                },
                required: ["target"],
              },
            },
          },
        },
        options: [
          { optionId: "accept", name: "Answer", kind: "allow_once" },
          { optionId: "decline", name: "Skip", kind: "reject_once" },
        ],
      } as ProtocolEvent);
    },
    toast: (message) => server["broadcast"]({ type: "error", message }),
    machineOffline: () => server.setConnection("machine-offline"),
    queue: (count) => server.setQueuedCount(count),
    drafts: (count) => server.setDraftCount(count),
    plan: (count) => server.setPlanSteps(count),
    runState: (state) => server.setRunState(state),
    toolCall: () => server.injectToolCall(false, true),
    stream: (text) => {
      if (!server["activeTurns"].has(open())) server["beginTurn"](open());
      server["appendEvent"](open(), agentText(text));
    },
    endTurn: () => {
      const turn = server["activeTurns"].get(open());
      if (turn !== undefined) server["endTurn"](open(), turn);
    },
    session: (id, patch) => void server["updateSession"](id, patch),
    order: (ids) => {
      const { state } = server as unknown as { state: { order: string[] } };
      state.order = [...ids, ...state.order.filter((id) => !ids.includes(id))];
      server["syncVersion"] += 1;
      server["broadcast"]({
        type: "sync_patch",
        state: "order",
        version: server["syncVersion"],
        value: state.order,
        confirmed: [],
        resync: false,
      });
    },
    addSession: (id, title) => {
      const { state } = server as unknown as {
        state: { sessions: SessionMeta[]; timelines: Map<string, unknown[]> };
      };
      const base = state.sessions.find((session) => session.id === "sess-live-review");
      if (base === undefined) return;
      const session: SessionMeta = { ...base, id, title, created_at_ms: Date.now() };
      state.sessions.unshift(session);
      state.timelines.set(id, []);
      server["broadcast"]({ type: "session_updated", session });
    },
  };
}
