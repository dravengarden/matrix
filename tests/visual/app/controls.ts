import { SUBAGENT_UPDATE } from "../../../web/src/subagents";
import type { MockMatrixServer } from "../../../storybook/src/runtime/mockMatrixServer";
import type { Controls } from "./contract";
import type { SubscriptionSnapshot } from "../../../web/src/subscriptionAccounts";
import type { CallApproval } from "../../../web/src/callApproval";
import type {
  ChildPendingInput,
  Event as ProtocolEvent,
  SessionMeta,
} from "../../../web/src/protocol";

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

/** The open session as it is before its first prompt, its agent not started. */
export function seedUnstarted(server: MockMatrixServer, sessionId: string): void {
  const { state } = server as unknown as {
    state: {
      queues: Map<string, unknown>;
      sessions: SessionMeta[];
      timelines: Map<string, unknown[]>;
    };
  };
  state.timelines.set(sessionId, []);
  state.queues.delete(sessionId);
  state.sessions = state.sessions.map((session) =>
    session.id === sessionId ? { ...session, status: "exited" } : session,
  );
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

const OPTIONS = [
  { kind: "allow_once", name: "Allow once", optionId: "allow_once" },
  { kind: "allow_always", name: "Always allow", optionId: "allow_always" },
  { kind: "reject_once", name: "Deny", optionId: "reject_once" },
];

function permission(id: string): ProtocolEvent {
  const command = `hawk route add ${id}.example 6006`;
  return {
    kind: "permission_request",
    options: OPTIONS,
    request_id: id,
    tool_call: { kind: "execute", rawInput: { command }, title: command, toolCallId: id },
  } as unknown as ProtocolEvent;
}

/** The open session's account has controls, and a prompt that waits for them. */
function accountControls(
  server: MockMatrixServer,
  open: () => string,
): Pick<Controls, "accountWait"> {
  let state = "ok";
  let owner = "";
  const fetchBefore = globalThis.fetch;
  globalThis.fetch = async (input, init) => {
    const response = await fetchBefore(input, init);
    const url = input instanceof Request ? input.url : String(input);
    if (!url.endsWith("/api/provider-accounts")) return response;
    const snapshot = (await response.json()) as SubscriptionSnapshot;
    owner = snapshot.dataset.user_id;
    const accounts = snapshot.registry.accounts
      .filter((account) => account.provider_id === "claude-code")
      .map((account) => ({
        account_id: account.id,
        provider_id: account.provider_id,
        admitted: true,
        requires_admission: false,
        state,
        revision: 1,
        fences: [],
        stop_confirmed: false,
        uncertain_effects: [],
      }));
    return Response.json({ ...snapshot, account_controls: { accounts, loaded: true } });
  };
  return {
    accountWait: (what) => {
      state = what === "hold" ? "verification_required" : "ok";
      server["updateSession"](open(), {
        owner_user_id: owner,
        status: "exited",
        resource_wait: undefined,
        resource_wait_kind: undefined,
        ...(what === "start_turn" && {
          resource_wait: "other sessions of this account start first",
          resource_wait_kind: what,
        }),
        ...(what === "hold" && { resource_wait: "this account requires verification" }),
      } as Partial<SessionMeta>);
      const text = "Then check the release notes once more.";
      server["queueFor"](open()).queue = what
        ? [
            {
              id: "waiting-1",
              cmid: "waiting-1",
              text,
              content: [{ type: "text", text }],
              origin: { kind: "owner" },
            } as never,
          ]
        : [];
      server["emitQueuePatch"](open());
    },
  };
}

/** Notes each answer that arrives, and serves the inputs of delegated tasks. */
function watchServer(server: MockMatrixServer, answers: string[], inputs: ChildPendingInput[]) {
  const handle = server.handleInbound.bind(server);
  server.handleInbound = (socket, message) => {
    if (message.type === "permission") answers.push(`${message.session_id}:${message.option_id}`);
    handle(socket, message);
  };
  const fetchBefore = globalThis.fetch;
  globalThis.fetch = async (input, init) => {
    const url = input instanceof Request ? input.url : String(input);
    const [, session, route] =
      /\/api\/sessions\/([^/]+)\/(calls\/approval|watches)$/.exec(url) ?? [];
    if (route === "watches") return Response.json({ child_inputs: inputs, watches: [] });
    if (route === "calls/approval") {
      const { decision } = JSON.parse(String(init?.body)) as { decision: string };
      answers.push(`${session}:${decision}`);
      return Response.json({ ok: true });
    }
    return fetchBefore(input, init);
  };
}

type RequestControls = Pick<
  Controls,
  | "answers"
  | "approval"
  | "approvalElsewhere"
  | "approvalReplaced"
  | "callApproval"
  | "delegatedApproval"
>;

function requestControls(server: MockMatrixServer, open: () => string): RequestControls {
  const answers: string[] = [];
  const inputs: ChildPendingInput[] = [];
  watchServer(server, answers, inputs);
  return {
    answers: () => answers,
    approval: () => server.injectApproval(),
    approvalElsewhere: () => {
      server["updateSession"]("sess-visual-1", {
        attention: { approvals: 1, questions: 0 },
        status: "busy",
      });
      server["appendEvent"]("sess-visual-1", permission("elsewhere"));
    },
    approvalReplaced: () => {
      const turn = server["activeTurns"].get(open());
      if (turn?.waitingRequestId === undefined) return;
      const next = permission("replacement");
      server["appendEvent"](open(), {
        kind: "permission_resolved",
        option_id: null,
        request_id: turn.waitingRequestId,
      } as unknown as ProtocolEvent);
      turn.waitingRequestId = "replacement";
      server["appendEvent"](open(), next);
    },
    callApproval: () => {
      const approval: CallApproval = {
        agents: ["codex"],
        caller: open(),
        items: [
          {
            agent: "codex",
            approval_request_id: "call-1",
            purpose: "review",
            summary: "Read the change",
          },
        ],
        prompt_revision: 1,
        reason: "calls_disabled",
        request_ids: ["call-1"],
        requests: 1,
        schema: 1,
        ttl_ms: 600_000,
      };
      server["broadcast"]({ approval, session_id: open(), type: "call_approval" });
    },
    delegatedApproval: () => {
      inputs.push({
        child: "sess-visual-1",
        input: {
          child: "sess-visual-1",
          kind: "permission",
          options: OPTIONS.map(({ kind, name, optionId }) => ({ id: optionId, kind, label: name })),
          request_id: "delegated",
          summary: "",
          title: "Run the release check",
        },
        relation: "spawned",
        task: "Release check",
      });
      server["broadcast"]({ session_id: open(), type: "peer_watches_updated" });
    },
  };
}

export function createControls(server: MockMatrixServer): Controls {
  const open = (): string => server.reviewSessionId() ?? "";
  return {
    ...requestControls(server, open),
    ...accountControls(server, open),
    disconnect: () => server.setConnection("offline"),
    connect: () => server.setConnection("online"),
    question: async () => {
      const id = open();
      // Loaded on use: the store must not start before the mock server is in.
      const { formRequest } = await import(
        "../../../web/src/desktop/attention/attentionBrowserFixtureState.ts"
      );
      server["updateSession"](id, { status: "busy", attention: { approvals: 0, questions: 1 } });
      const { session_id: _session, seq: _seq, ...request } = formRequest(id, 0);
      server["appendEvent"](id, request as ProtocolEvent);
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
    agents: (count, revision) => {
      if (!server["activeTurns"].has(open())) server["beginTurn"](open());
      for (let index = 1; index <= count; index += 1) {
        server["appendEvent"](
          open(),
          update({
            sessionUpdate: SUBAGENT_UPDATE,
            sessionId: `agent-${index}`,
            revision,
            observedSeq: revision,
            state: "running",
            title: `Check part ${index}`,
            prompt: `Check part ${index} of the change.`,
            toolCalls: revision,
            messages: 1,
            activity: [
              {
                id: `read-${revision}`,
                kind: "tool",
                status: "completed",
                title: `Read step ${revision}`,
                toolKind: "read",
              },
            ],
          }),
        );
      }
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
