// What the original page needs for the new service, beside the migrated tests.
import { beforeEach, expect, test } from "bun:test";
import { backgroundWorkItem } from "../../web/src/backgroundWorkModel";
import { buildTaskSummaries, type TaskInputs } from "../../web/src/backgroundTasks";
import { attentionOwner } from "../../web/src/desktop/attention/attentionRequests";
import type { ManagedCallSummary } from "../../web/src/managedCalls";
import type { Envelope, SessionMeta } from "../../web/src/protocol";
import { sessionMachinePresentation } from "../../web/src/sessionExecution";
import { applyEnvelope, mergeEvents, mergeSnapshot } from "../../web/src/storeTimeline";
import { beginStreamEpoch } from "../../web/src/streamFold";

beforeEach(() => beginStreamEpoch());

const text = (env: Envelope): string =>
  env.kind === "update" ? (env.update.content?.text ?? "") : "";

test("joined adapter replays overlapping raw windows after two cuts exactly once", () => {
  const id = "n-stream";
  const rows = Array.from({ length: 700 }, (_, i): Envelope => ({
    session_id: id,
    seq: i + 1,
    kind: "update",
    update: {
      sessionUpdate: "agent_message_chunk",
      content: { type: "text", text: i % 7 ? String(i) + " " : "again " },
      messageId: "m",
    },
  }));
  let timeline = new Map<string, Envelope[]>();
  for (const [start, end] of [[0, 211], [230, 510], [529, 700]] as const) {
    for (const row of rows.slice(start, end)) timeline = applyEnvelope(timeline, row);
    if (end === 700) break;
    beginStreamEpoch();
    timeline = mergeSnapshot(timeline, id, rows.slice(end - 109, end + 19));
    timeline = mergeEvents(timeline, id, rows.slice(end - 200, end - 109));
  }
  expect(timeline.get(id)?.map(text).join("")).toBe(rows.map(text).join(""));
});

test("a row draws the Machine name and decides by its ID", () => {
  const session: SessionMeta = {
    id: "n-a", provider: "codex", cwd: "/", title: "A", status: "running", machine_id: "host-one",
  };
  expect(sessionMachinePresentation(session).label).toBe("host-one");
  expect(sessionMachinePresentation({ ...session, machine_name: "studio" })).toMatchObject({
    visible: true, remote: false, label: "studio", description: "Machine: Studio",
  });
  // A name which equals another ID does not make the session remote or local.
  expect(sessionMachinePresentation({ ...session, machine_name: "local" })).toMatchObject({
    visible: true, remote: false,
  });
});

test("an approval tells the Machine name", () => {
  const session = {
    id: "n-a", provider: "codex", cwd: "/", title: "A", status: "running", machine_id: "host-one",
    workspace_name: "demo",
  } satisfies SessionMeta;
  expect(attentionOwner("n-a", session).where).toBe("host-one · demo");
  expect(attentionOwner("n-a", { ...session, machine_name: "studio" } as SessionMeta).where).toBe("studio · demo");
});

test("the hint of a call tells the Machine name, an offline Machine is found by its ID", () => {
  const call: ManagedCallSummary & { machine_name?: string } = {
    call_id: "c", request_id: "c", provider: "codex", purpose: "task", labels: { title: "Check" },
    placement: { parent_session_id: "n-p", machine_id: "host-one", workspace_id: "demo" },
    child_session_id: "n-c", state: "running", created_at_ms: 1, updated_at_ms: 1,
    input_revision: null, has_result: false, runtime_machine_id: "host-one",
    provider_version: null, cancel_requested: false, error: null,
  };
  const route = (row: ManagedCallSummary, unreachableMachines = new Set<string>()) => {
    const [task] = buildTaskSummaries({
      subagents: [], calls: [row], pending: [], unreachableMachines,
    } as unknown as TaskInputs);
    if (task === undefined) throw new Error("No task");
    return { route: backgroundWorkItem(task).route, health: task.health };
  };
  expect(route(call).route).toBe("host-one");
  const named = { ...call, machine_name: "studio" };
  expect(route(named).route).toBe("studio");
  expect(route(named, new Set(["host-one"])).health).not.toBe(route(named).health);
});
