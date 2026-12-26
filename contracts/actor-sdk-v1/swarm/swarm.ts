import { Refusal } from "../refusal.ts";
import { transition } from "../transition.ts";
import type { ActorSnapshot, EffectIntent, Json, TransitionEnvelope } from "../types.ts";

/** Which agent runs a member. The Pack never interprets these names. */
export type MemberAgent = {
  readonly provider: string;
  readonly preset: string | null;
  readonly model: string | null;
};

export type Participant = {
  /** A member ID, "coordinator" or "owner". */
  readonly id: string;
  readonly name: string;
  readonly kind: "coordinator" | "worker" | "owner";
};

export type NewMember = {
  readonly member_id: string;
  readonly name: string;
  readonly channel: string;
  readonly agent: MemberAgent;
  readonly workspace: string;
  readonly write: boolean;
  readonly mcp: boolean;
};

export type SwarmMember = NewMember & {
  /** Whether its worker is wanted and exists. The host knows if it is busy. */
  readonly status: "starting" | "running" | "failed" | "stopped";
  readonly held: boolean;
  /** The host's handle for the worker, and the session it runs in. */
  readonly worker_id: string | null;
  readonly session_id: string | null;
  readonly error: string | null;
  /** Messages up to here that name the member have been handed to it. */
  readonly delivered_seq: number;
  /** The start or wake that has not reported yet. */
  readonly pending: { readonly effect_id: string; readonly through: number } | null;
  readonly created_at_ms: number;
  readonly updated_at_ms: number;
};

export type SwarmTask = {
  readonly task_id: string;
  readonly channel: string;
  readonly title: string;
  readonly body: string;
  readonly status: "pending" | "in_progress" | "completed" | "cancelled";
  readonly claimed_by_id: string | null;
  readonly claimed_by_name: string | null;
  readonly result_summary: string | null;
  readonly created_at_ms: number;
  readonly updated_at_ms: number;
};

export type SwarmMessage = {
  readonly seq: number;
  readonly channel: string;
  readonly sender_id: string;
  readonly sender_name: string;
  readonly sender_kind: Participant["kind"];
  readonly body: string;
  readonly mentions: readonly string[];
  readonly created_at_ms: number;
};

/** What an operation did, so that a retry gets the same answer. */
export type SwarmResult = {
  readonly op: string;
  readonly action: string;
  readonly error?: string;
  readonly members?: readonly string[];
  readonly task_id?: string | null;
  readonly seq?: number;
};

export type SwarmState = {
  readonly swarm_id: string;
  readonly title: string;
  readonly state: "active" | "closed";
  readonly plan: Json;
  readonly next_seq: number;
  /** Charged against the limit when proposed, whether or not they went out. */
  readonly prompts: number;
  readonly members: readonly SwarmMember[];
  readonly tasks: readonly SwarmTask[];
  readonly messages: readonly SwarmMessage[];
  /** Read position by participant and channel. */
  readonly cursors: { readonly [participant: string]: { readonly [channel: string]: number } };
  readonly results: readonly SwarmResult[];
  readonly created_at_ms: number;
  readonly updated_at_ms: number;
  readonly closed_at_ms: number | null;
};

type NewTask = Pick<SwarmTask, "task_id" | "channel" | "title" | "body">;

export type SwarmInput =
  | {
      readonly type: "add";
      readonly swarm_id: string;
      readonly title: string;
      readonly members: readonly (NewMember & { readonly prompt: string })[];
      readonly tasks: readonly NewTask[];
    }
  | { readonly type: "title"; readonly swarm_id: string; readonly title: string }
  | {
      readonly type: "plan";
      readonly swarm_id: string;
      readonly title: string;
      readonly plan: Json;
      readonly tasks: readonly NewTask[];
    }
  | {
      readonly type: "post";
      readonly by: Participant;
      readonly channel: string;
      readonly body: string;
      readonly mentions: readonly string[];
    }
  | {
      readonly type: "read";
      readonly by: Participant;
      readonly channel: string;
      readonly through: number;
    }
  | { readonly type: "claim"; readonly by: Participant; readonly channel: string | null }
  | {
      readonly type: "complete";
      readonly by: Participant;
      readonly task_id: string;
      readonly summary: string;
    }
  | { readonly type: "hold" | "resume" | "kill"; readonly member_id: string }
  | { readonly type: "model"; readonly member_id: string; readonly model: string }
  | { readonly type: "close" }
  | {
      readonly type: "matrix.effect";
      readonly payload: {
        readonly effectId: string;
        readonly kind: string;
        readonly outcome: string;
        readonly result: { readonly [key: string]: Json } | null;
      };
    };

export const START_WORKER = "swarm.start_worker";
export const WAKE_MEMBER = "swarm.wake_member";
export const STOP_WORKER = "swarm.stop_worker";

const MAX_MEMBERS = 16;
const MAX_TASKS = 64;
const MAX_MESSAGES = 200;
const MAX_RESULTS = 100;
/** The host refuses prompts over 64 KiB. The board has the rest. */
const MAX_WAKE_BYTES = 48_000;
/**
 * Prompts one swarm may cause. A start or wake is one, and the notice that its
 * turn ended prompts the coordinator once more.
 */
const MAX_PROMPTS = 200;
const PROMPTS_PER_TURN = 2;
/** The host reads at most 1 MiB of a proposal, prompts included. */
const MAX_STATE_BYTES = 600_000;

type Draft = { state: SwarmState; readonly effects: EffectIntent[] };

const live = (member: SwarmMember) => member.status === "starting" || member.status === "running";

function openSwarm(
  state: SwarmState | null,
  swarm_id: string,
  title: string,
  now: number,
): SwarmState {
  if (state?.state === "active") return state;
  return {
    swarm_id,
    title,
    state: "active",
    plan: {},
    next_seq: 1,
    prompts: 0,
    members: [],
    tasks: [],
    messages: [],
    cursors: {},
    results: state?.results ?? [],
    created_at_ms: now,
    updated_at_ms: now,
    closed_at_ms: null,
  };
}

function updateMember(
  draft: Draft,
  found: SwarmMember,
  now: number,
  change: (member: SwarmMember) => Partial<SwarmMember>,
): SwarmMember {
  const updated = { ...found, ...change(found), updated_at_ms: now };
  draft.state = {
    ...draft.state,
    members: draft.state.members.map((member) => (member === found ? updated : member)),
  };
  return updated;
}

const size = (value: Json | SwarmState) => new TextEncoder().encode(JSON.stringify(value)).length;

function stopWorker(draft: Draft, member: SwarmMember, opId: string, kill: boolean): void {
  if (member.worker_id === null) return;
  draft.effects.push({
    effectId: `${opId}:stop:${member.member_id}`,
    // Stopping twice does no harm.
    class: "idempotent",
    payload: {
      kind: STOP_WORKER,
      member_id: member.member_id,
      worker_id: member.worker_id,
      kill,
    },
  });
}

/**
 * Hand each member the messages that name it, one wake at a time. A wake is a
 * prompt, so it is proposed once, whatever becomes of it.
 */
function wakeMembers(draft: Draft, now: number): void {
  for (const member of draft.state.members) {
    if (member.status !== "running" || member.held || member.pending !== null) continue;
    if (draft.state.prompts + PROMPTS_PER_TURN > MAX_PROMPTS) return;
    const unread = draft.state.messages.filter(
      (message) =>
        message.seq > member.delivered_seq &&
        message.channel === member.channel &&
        message.sender_id !== member.member_id &&
        message.mentions.includes(member.name),
    );
    let text = `[Swarm ${member.channel}] New messages for you:`;
    let through = 0;
    for (const message of unread) {
      const line = `\n#${message.seq} ${message.sender_name}: ${message.body}`;
      if (through > 0 && size(text + line) > MAX_WAKE_BYTES) break;
      text += line;
      through = message.seq;
    }
    if (through === 0 || member.worker_id === null) continue;
    const effectId = `${draft.state.swarm_id}:wake:${draft.state.prompts}`;
    draft.effects.push({
      effectId,
      class: "unverifiable",
      payload: {
        kind: WAKE_MEMBER,
        member_id: member.member_id,
        worker_id: member.worker_id,
        text,
      },
    });
    draft.state = { ...draft.state, prompts: draft.state.prompts + PROMPTS_PER_TURN };
    updateMember(draft, member, now, () => ({
      pending: { effect_id: effectId, through },
    }));
  }
}

function post(
  draft: Draft,
  by: Participant,
  channel: string,
  body: string,
  explicit: readonly string[],
  now: number,
): number {
  const inBody = [...body.matchAll(/@([a-z0-9][a-z0-9_-]*)/g)].map((match) => match[1] ?? "");
  const named = new Set([...explicit, ...inBody]);
  // Only people who steer the swarm may wake all of it.
  const everyone = named.has("all") && by.kind !== "worker";
  const mentions = draft.state.members
    .filter((member) => live(member) && (everyone || named.has(member.name)))
    .map((member) => member.name);
  if (named.has("coordinator")) mentions.push("coordinator");
  const seq = draft.state.next_seq;
  draft.state = {
    ...draft.state,
    next_seq: seq + 1,
    messages: [
      ...draft.state.messages,
      {
        seq,
        channel,
        sender_id: by.id,
        sender_name: by.name,
        sender_kind: by.kind,
        body,
        mentions,
        created_at_ms: now,
      },
    ].slice(-MAX_MESSAGES),
  };
  return seq;
}

function addTasks(draft: Draft, tasks: readonly NewTask[], now: number): void | Refusal {
  const known = new Set(draft.state.tasks.map((task) => task.task_id));
  const added = tasks
    .filter((task) => !known.has(task.task_id))
    .map(
      (task): SwarmTask => ({
        ...task,
        status: "pending",
        claimed_by_id: null,
        claimed_by_name: null,
        result_summary: null,
        created_at_ms: now,
        updated_at_ms: now,
      }),
    );
  if (draft.state.tasks.length + added.length > MAX_TASKS) return new Refusal("swarm_task_limit");
  draft.state = { ...draft.state, tasks: [...draft.state.tasks, ...added] };
}

function addMembers(
  draft: Draft,
  input: Extract<SwarmInput, { type: "add" }>,
  opId: string,
  now: number,
): SwarmResult | Refusal {
  const taken = draft.state.members.filter(live);
  if (taken.length + input.members.length > MAX_MEMBERS) return new Refusal("swarm_total_limit");
  if (input.members.some(({ name }) => taken.some((member) => member.name === name)))
    return new Refusal("name_conflict");
  const prompts = draft.state.prompts + input.members.length * PROMPTS_PER_TURN;
  if (prompts > MAX_PROMPTS) return new Refusal("swarm_prompt_limit");
  draft.state = { ...draft.state, prompts };
  const refusal = addTasks(draft, input.tasks, now);
  if (refusal !== undefined) return refusal;
  const members = input.members.map(({ prompt, ...member }): SwarmMember => {
    const effectId = `${opId}:start:${member.member_id}`;
    draft.effects.push({
      effectId,
      class: "unverifiable",
      payload: { kind: START_WORKER, ...member, prompt },
    });
    return {
      ...member,
      status: "starting",
      held: false,
      worker_id: null,
      session_id: null,
      error: null,
      delivered_seq: draft.state.next_seq - 1,
      pending: { effect_id: effectId, through: 0 },
      created_at_ms: now,
      updated_at_ms: now,
    };
  });
  // Ended members make room, oldest first.
  const ended = draft.state.members.filter((member) => !live(member)).slice(-MAX_MEMBERS);
  draft.state = { ...draft.state, members: [...ended, ...taken, ...members] };
  return { op: opId, action: "add", members: members.map((member) => member.member_id) };
}

function claim(draft: Draft, by: Participant, channel: string | null, now: number): string | null {
  const next = draft.state.tasks.find(
    (task) => task.status === "pending" && (channel === null || task.channel === channel),
  );
  if (next === undefined) return null;
  draft.state = {
    ...draft.state,
    tasks: draft.state.tasks.map((task) =>
      task === next
        ? {
            ...task,
            status: "in_progress",
            claimed_by_id: by.id,
            claimed_by_name: by.name,
            updated_at_ms: now,
          }
        : task,
    ),
  };
  return next.task_id;
}

function complete(
  draft: Draft,
  { by, task_id, summary }: Extract<SwarmInput, { type: "complete" }>,
  now: number,
): number | Refusal {
  const found = draft.state.tasks.find((task) => task.task_id === task_id);
  if (found === undefined) return new Refusal("task_not_found");
  if (found.status !== "in_progress") return new Refusal("task_not_in_progress");
  if (found.claimed_by_id !== by.id) return new Refusal("task_not_claimed_by_caller");
  draft.state = {
    ...draft.state,
    tasks: draft.state.tasks.map((task) =>
      task === found
        ? { ...task, status: "completed", result_summary: summary, updated_at_ms: now }
        : task,
    ),
  };
  return post(draft, by, found.channel, `Completed "${found.title}". ${summary}`.trim(), [], now);
}

/** Take the host's answer to a start or wake. Stops need none. */
function settle(
  draft: Draft,
  { effectId, outcome, result }: Extract<SwarmInput, { type: "matrix.effect" }>["payload"],
  opId: string,
  now: number,
): void {
  // The members of an earlier swarm of this session are gone, and so are their workers.
  const found = draft.state.members.find((member) => member.pending?.effect_id === effectId);
  if (found?.pending == null) return;
  const { through } = found.pending;
  const applied = outcome === "applied";
  const text = (value: Json | undefined) => (typeof value === "string" ? value : null);
  const error = applied
    ? null
    : (text(result?.["error"]) ?? `the host reported the outcome ${outcome}`);
  const member = updateMember(draft, found, now, (was) => ({
    pending: null,
    worker_id: was.worker_id ?? text(result?.["worker_id"]),
    session_id: was.session_id ?? text(result?.["session_id"]),
    // Messages a refused wake named stay on the board for the member to read.
    delivered_seq: Math.max(was.delivered_seq, through),
    error,
    ...(was.status === "starting"
      ? { status: applied ? ("running" as const) : ("failed" as const) }
      : {}),
  }));
  // It was stopped while its worker was starting.
  if (found.worker_id === null && !live(member)) stopWorker(draft, member, opId, true);
}

function apply(
  draft: Draft,
  input: Exclude<SwarmInput, { type: "matrix.effect" }>,
  opId: string,
  now: number,
): SwarmResult | Refusal | Error {
  const done = (more: Partial<SwarmResult> = {}): SwarmResult => ({
    op: opId,
    action: input.type,
    ...more,
  });
  if (draft.state.state !== "active" && input.type !== "read" && input.type !== "kill")
    return new Refusal("swarm_not_active");
  switch (input.type) {
    case "add":
      return addMembers(draft, input, opId, now);
    case "title":
      draft.state = { ...draft.state, title: input.title };
      return done();
    case "plan": {
      const refusal = addTasks(draft, input.tasks, now);
      if (refusal !== undefined) return refusal;
      draft.state = { ...draft.state, plan: input.plan };
      return done();
    }
    case "post": {
      const seq = post(draft, input.by, input.channel, input.body, input.mentions, now);
      if (input.by.kind !== "worker") {
        const named = draft.state.messages.at(-1)?.mentions ?? [];
        for (const member of draft.state.members)
          if (member.held && named.includes(member.name))
            updateMember(draft, member, now, () => ({ held: false }));
      }
      return done({ seq });
    }
    case "read": {
      const { [input.by.id]: read = {} } = draft.state.cursors;
      const through = Math.min(input.through, draft.state.next_seq - 1);
      const seq = Math.max(read[input.channel] ?? 0, through);
      draft.state = {
        ...draft.state,
        cursors: { ...draft.state.cursors, [input.by.id]: { ...read, [input.channel]: seq } },
      };
      return done({ seq });
    }
    case "claim":
      return done({ task_id: claim(draft, input.by, input.channel, now) });
    case "complete": {
      const seq = complete(draft, input, now);
      return seq instanceof Refusal ? seq : done({ task_id: input.task_id, seq });
    }
    case "hold": {
      const found = draft.state.members.find((other) => other.member_id === input.member_id);
      if (found === undefined) return new Refusal("member_not_found");
      const member = updateMember(draft, found, now, () => ({ held: true }));
      stopWorker(draft, member, opId, false);
      return done({ members: [input.member_id] });
    }
    case "resume": {
      const found = draft.state.members.find((other) => other.member_id === input.member_id);
      if (found === undefined) return new Refusal("member_not_found");
      const member = updateMember(draft, found, now, () => ({ held: false }));
      return done({ members: [member.member_id] });
    }
    case "model": {
      const found = draft.state.members.find((other) => other.member_id === input.member_id);
      if (found === undefined) return new Refusal("member_not_found");
      const member = updateMember(draft, found, now, (was) => ({
        agent: { ...was.agent, model: input.model },
      }));
      return done({ members: [member.member_id] });
    }
    case "kill": {
      const found = draft.state.members.find((other) => other.member_id === input.member_id);
      if (found === undefined) return new Refusal("member_not_found");
      const member = updateMember(draft, found, now, () => ({ status: "stopped" }));
      stopWorker(draft, member, opId, true);
      return done({ members: [input.member_id] });
    }
    case "close":
      for (const member of draft.state.members) {
        stopWorker(draft, member, opId, true);
        if (live(member)) updateMember(draft, member, now, () => ({ status: "stopped" }));
      }
      draft.state = {
        ...draft.state,
        state: "closed",
        closed_at_ms: now,
        tasks: draft.state.tasks.map((task) =>
          task.status === "completed" ? task : { ...task, status: "cancelled", updated_at_ms: now },
        ),
      };
      return done();
    default:
      return new Error("Unknown swarm input");
  }
}

/** Decide one input. A refusal commits too, so that a retry gets it again. */
export function proposeSwarm(
  { actorId, version, state: before }: ActorSnapshot<SwarmState | null>,
  opId: string,
  input: SwarmInput,
  now: number,
): TransitionEnvelope<SwarmState> {
  const creates = input.type === "add" || input.type === "title" || input.type === "plan";
  if (before === null && !creates) throw new Error("No swarm yet");
  const state = creates ? openSwarm(before, input.swarm_id, input.title, now) : before;
  if (state === null) throw new Error("No swarm yet");
  let draft: Draft = { state, effects: [] };
  let error: string | undefined;
  if (input.type === "matrix.effect") {
    settle(draft, input.payload, opId, now);
  } else {
    let result = apply(draft, input, opId, now);
    if (result instanceof Error) throw result;
    if (!(result instanceof Refusal)) {
      while (draft.state.messages.length > 1 && size(draft.state) > MAX_STATE_BYTES)
        draft.state = { ...draft.state, messages: draft.state.messages.slice(1) };
      if (size(draft.state) > MAX_STATE_BYTES) result = new Refusal("swarm_too_large");
    }
    if (result instanceof Refusal) {
      error = result.code;
      draft = { state, effects: [] };
      result = { op: opId, action: input.type, error };
    }
    draft.state = { ...draft.state, results: [...draft.state.results, result].slice(-MAX_RESULTS) };
  }
  if (draft.state.state === "active") wakeMembers(draft, now);
  const next = transition<SwarmState>(actorId, version, opId)
    .setState({ ...draft.state, updated_at_ms: now })
    .appendLog({ event: input.type, ...(error === undefined ? {} : { error }) });
  for (const intent of draft.effects) next.reserveEffect(intent);
  return next.build();
}
