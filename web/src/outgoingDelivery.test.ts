import { test } from "bun:test";
import { assertEquals } from "../../tools/test-assert.ts";
import {
  machineWait,
  OUTGOING_ECHO_GRACE_MS,
  type OutgoingSession,
  outgoingQueueRows,
  outgoingWait,
  queuedPanelRows,
  queueOrderFromPanel,
  type OutgoingQueueOptions,
  retainDepartedOutgoing,
} from "./outgoingDelivery.ts";
import type { MachineSummary } from "./protocol.ts";
import type { QueuedMessage } from "./store/types.ts";

const owner = { kind: "owner" } as const;

function row(id: string, extra: Partial<QueuedMessage> = {}): QueuedMessage {
  return { id, text: id, attachments: [], cmid: `c-${id}`, serverOrigin: owner, ...extra };
}

function machine(
  connected: boolean,
  status: MachineSummary["status"] = connected ? "online" : "reconnecting",
): MachineSummary {
  return {
    id: "ovh",
    display_name: "ovh",
    platform: "linux",
    architecture: "x86_64",
    status,
    local: false,
    connected,
    schedulable: true,
    workspaces: [],
    components: [],
  } as unknown as MachineSummary;
}

const idle: OutgoingSession = { status: "running", machine_id: "ovh" };
const open = { held: false, agentSwitchPending: false };
const online = [machine(true)];

function assertPartition(
  session: OutgoingSession | undefined,
  queue: readonly QueuedMessage[],
  machines: readonly MachineSummary[],
  options: OutgoingQueueOptions,
  expectedOutgoing: readonly QueuedMessage[],
): void {
  const outgoing = outgoingQueueRows(session, queue, machines, options);
  const panel = queuedPanelRows(session, queue, machines, options);
  assertEquals(outgoing, expectedOutgoing);
  assertEquals(
    outgoing.filter((row) => panel.some((item) => item.id === row.id)),
    [],
  );
  assertEquals([...outgoing, ...panel], queue);
}

test("only the confirmed queue head can be outgoing; every follower stays in Queue", () => {
  const a = row("a");
  const b = row("b");
  const queue = [a, b];
  assertPartition(idle, queue, online, open, [a]);
  assertPartition({ ...idle, status: "starting" }, queue, online, open, [a]);
  assertPartition({ ...idle, status: "starting" }, [a], online, open, [a]);
  assertPartition({ ...idle, status: "busy" }, [b], online, open, []);
  assertPartition(idle, [b], online, { ...open, handoffPending: true }, []);
  // Cancellation (still starting) promotes exactly the next head.
  assertPartition({ ...idle, status: "starting" }, [b], online, open, [b]);
});

test("Transcript and Queue partition all lifecycle, Machine, admission and hold states", () => {
  const queue = [row("a"), row("b")];
  for (const status of [
    "starting",
    "running",
    "busy",
    "exited",
    "crashed",
    "interrupted",
  ] as const) {
    for (const connected of [true, false]) {
      for (const resourceWait of [false, true]) {
        const machines = [machine(connected)];
        for (const paused of [false, true]) {
          for (const held of [false, true]) {
            for (const agentSwitchPending of [false, true]) {
              const session: OutgoingSession = {
                ...idle,
                status,
                paused,
                ...(resourceWait ? { resource_wait: "Waiting for resources" } : {}),
              };
              const dispatchable =
                status === "starting" ||
                status === "running" ||
                (status !== "busy" && (resourceWait || !connected));
              const claimHead = dispatchable && !paused && !held && !agentSwitchPending;
              assertPartition(
                session,
                queue,
                machines,
                { held, agentSwitchPending },
                claimHead ? queue.slice(0, 1) : [],
              );
            }
          }
        }
      }
    }
  }
  assertPartition(undefined, queue, online, open, []);
  assertPartition(idle, [], online, open, []);
});

test("an ineligible head leaves the whole queue in the panel; never skip to a follower", () => {
  const peer = { kind: "peer", from_session: "s" } as const;
  const ineligible = [
    row("committing", { status: "committing" }),
    row("pending", { status: "pending" }),
    row("sending", { status: "sending" }),
    row("failed", { status: "failed" }),
    row("peer", { serverOrigin: peer }),
    row("automation", { serverOrigin: { kind: "automation" } }),
    row("wrap", { wrapUp: true }),
    row("scheduled", { schedule: { fire_at_ms: 100, delivery: "back" } }),
    { ...row("legacy"), serverOrigin: undefined },
    { ...row("anon"), cmid: undefined },
  ];
  const b = row("b");
  for (const head of ineligible) {
    assertPartition(idle, [head, b], online, open, []);
    assertPartition(idle, [b, head], online, open, [b]);
  }
});

test("reordering the visible followers preserves the outgoing head on the wire", () => {
  const queue = [row("a"), row("b"), row("c")];
  const panel = queuedPanelRows(idle, queue, online, open);
  assertEquals(
    panel.map((r) => r.id),
    ["b", "c"],
  );
  assertEquals(queueOrderFromPanel(queue, ["c", "b"]), ["a", "c", "b"]);
  assertEquals(queueOrderFromPanel(queue, ["c", "a", "b"]), ["c", "a", "b"]);
  assertEquals(queueOrderFromPanel([row("a"), row("c"), row("d")], ["c", "b"]), ["a", "c", "d"]);
  assertEquals(
    queueOrderFromPanel([row("native", { currentTurn: true }), ...queue], ["c", "b", "c"]),
    ["a", "c", "b"],
  );
});

test("the wait names the disconnected Machine before resources or lifecycle", () => {
  assertEquals(
    outgoingWait({ ...idle, resource_wait: "Waiting for resources" }, [machine(false)]),
    {
      label: "Waiting for Machine ovh to reconnect",
      tone: "waiting",
    },
  );
  assertEquals(
    outgoingWait(idle, [machine(false, "updating")]).label,
    "Waiting for Machine ovh to finish updating",
  );
  assertEquals(outgoingWait({ ...idle, resource_wait: "Waiting for resources" }, online), {
    label: "Waiting for resources",
    tone: "waiting",
  });
  assertEquals(
    outgoingWait({ ...idle, resource_wait: "x", resource_wait_kind: "start_turn" }, online),
    { label: "Waiting for another session to start", tone: "turn" },
  );
  assertEquals(outgoingWait({ ...idle, status: "starting" }, online).label, "Starting the agent…");
  assertEquals(outgoingWait(idle, online), { label: "Sending…", tone: "progress" });
});

test("a refused start stays on its row with the reason and offers a reload", () => {
  const refused: OutgoingSession = {
    ...idle,
    status: "exited",
    resource_wait: "an earlier worker still runs",
    resource_wait_action: "reload",
  };
  assertPartition(refused, [row("a"), row("b")], online, open, [row("a")]);
  assertEquals(outgoingWait(refused, online), {
    label: "An earlier worker still runs. Reload the session runtime to go on",
    tone: "waiting",
    reload: true,
  });
  // The Machine is gone: a reload would not help either.
  assertEquals(outgoingWait(refused, [machine(false)]).reload, undefined);
});

test("an unknown or local Machine never claims a wait", () => {
  assertEquals(machineWait(idle, []), null);
  assertEquals(machineWait({ machine_id: "local" }, [machine(false)]), null);
  assertEquals(machineWait({}, [machine(false)]), null);
});

test("a row that left the queue lingers until its echo, a draft, or the grace ends", () => {
  const a = row("a");
  const notEchoed = (): boolean => false;
  const lingering = retainDepartedOutgoing([a], [], [], [], notEchoed, 1_000);
  assertEquals(
    lingering.map((item) => item.row.id),
    ["a"],
  );
  assertEquals(
    retainDepartedOutgoing([], lingering, [], [], (r) => r.id === "a", 1_100),
    [],
  );
  assertEquals(
    retainDepartedOutgoing([], lingering, [], [{ ...a, id: "draft-1" }], notEchoed, 1_100),
    [],
  );
  assertEquals(
    retainDepartedOutgoing([], lingering, [], [], notEchoed, 1_000 + OUTGOING_ECHO_GRACE_MS),
    [],
  );
  assertEquals(retainDepartedOutgoing([], lingering, [], [], notEchoed, 2_000).length, 1);
});

test("a row still queued, or requeued under a new id, never lingers twice", () => {
  const a = row("a");
  assertEquals(
    retainDepartedOutgoing([a], [], [a], [], () => false, 1_000),
    [],
  );
  assertEquals(
    retainDepartedOutgoing([a], [], [{ ...a, id: "a-requeued" }], [], () => false, 1_000),
    [],
  );
  const once = retainDepartedOutgoing([a], [], [], [], () => false, 1_000);
  assertEquals(
    retainDepartedOutgoing([a], once, [], [], () => false, 1_100).map((item) => item.leftAt),
    [1_000],
  );
});
