import { apiFetch, apiFetchText, apiParseJson } from "./httpClient";

export type SwarmState = "active" | "closed";
export type SwarmMemberState =
  | "starting"
  | "working"
  | "waiting"
  | "stopping"
  | "failed"
  | "killed";
export type SwarmSenderKind = "coordinator" | "worker" | "owner";
export type SwarmTaskStatus = "pending" | "in_progress" | "completed" | "cancelled";

export interface SwarmRecord {
  swarm_id: string;
  coordinator_session_id: string;
  title: string;
  state: SwarmState;
  plan: unknown;
  next_message_seq: number;
  prompts: number;
  created_at_ms: number;
  updated_at_ms: number;
  closed_at_ms: number | null;
}

export interface SwarmMemberRecord {
  member_id: string;
  swarm_id: string;
  name: string;
  /** Null until its worker has started. */
  session_id: string | null;
  subagent_id: string | null;
  provider: string;
  preset: string | null;
  model: string | null;
  workspace_mode: "share" | "branch";
  workspace_path: string | null;
  branch_name: string | null;
  enable_write_tools: boolean;
  enable_mcp_tools: boolean;
  channels: string[];
  state: SwarmMemberState;
  held: boolean;
  turn_count: number;
  last_error: string | null;
  created_at_ms: number;
  updated_at_ms: number;
}

export interface SwarmMessageRecord {
  swarm_id: string;
  seq: number;
  channel: string;
  sender_participant_id: string;
  sender_name: string;
  sender_kind: SwarmSenderKind;
  body: string;
  mentions: string[];
  created_at_ms: number;
}

export interface SwarmTaskRecord {
  swarm_id: string;
  task_id: string;
  channel: string;
  title: string;
  body: string;
  status: SwarmTaskStatus;
  claimed_by_id: string | null;
  claimed_by_name: string | null;
  result_summary: string | null;
  created_at_ms: number;
  updated_at_ms: number;
}

export interface SwarmReadCursorRecord {
  swarm_id: string;
  participant_id: string;
  channel: string;
  last_read_seq: number;
}

export interface SwarmStatusView {
  swarm: SwarmRecord | null;
  members: SwarmMemberRecord[];
  tasks: SwarmTaskRecord[];
  cursors: SwarmReadCursorRecord[];
  role: "coordinator" | "worker";
  self_member_id?: string;
  self_member_name?: string;
  visible_channels: string[];
}

export interface SwarmMessagesResponse {
  messages: SwarmMessageRecord[];
  effective_since: number;
  highest_returned_seq: number;
}

async function parseJsonOrThrow<T>(res: Response): Promise<T> {
  const text = await apiFetchText(res, true);
  let parsed: unknown = null;
  if (text.length === 0 && res.ok) apiParseJson(res, "null");
  if (text.length > 0) {
    try {
      parsed = apiParseJson(res, text);
    } catch {
      parsed = null;
    }
  }
  if (!res.ok) {
    const errObj =
      parsed && typeof parsed === "object" && "error" in parsed
        ? (parsed as { error?: { message?: string } }).error
        : undefined;
    const msg =
      typeof errObj?.message === "string" && errObj.message.length > 0
        ? errObj.message
        : `Swarm request failed (${String(res.status)})`;
    throw new Error(msg);
  }
  return parsed as T;
}

function swarmBase(sessionId: string): string {
  return `/api/sessions/${encodeURIComponent(sessionId)}/swarm`;
}

export async function fetchSwarmStatus(
  sessionId: string,
  signal?: AbortSignal,
): Promise<SwarmStatusView | null> {
  const res = await apiFetch(swarmBase(sessionId), {
    expectedStatuses: [404, 503],
    cache: "no-store",
    ...(signal === undefined ? {} : { signal }),
  });
  // 503: this host does not offer Swarm.
  if (res.status === 404 || res.status === 503) return null;
  return parseJsonOrThrow<SwarmStatusView>(res);
}

export async function fetchSwarmMessages(
  sessionId: string,
  options: { channel?: string; since?: number; limit?: number; tail?: boolean } = {},
  signal?: AbortSignal,
): Promise<SwarmMessagesResponse> {
  const params = new URLSearchParams();
  if (options.channel) params.set("channel", options.channel);
  if (options.since !== undefined) params.set("since", String(options.since));
  if (options.limit !== undefined) params.set("limit", String(options.limit));
  if (options.tail) params.set("tail", "true");
  const qs = params.toString();
  const url = `${swarmBase(sessionId)}/messages${qs ? `?${qs}` : ""}`;
  const res = await apiFetch(url, {
    cache: "no-store",
    ...(signal === undefined ? {} : { signal }),
  });
  return parseJsonOrThrow<SwarmMessagesResponse>(res);
}

export async function postSwarmMessage(
  sessionId: string,
  payload: { channel?: string; body: string; operation_id?: string },
): Promise<{ message: SwarmMessageRecord; replayed: boolean }> {
  const res = await apiFetch(`${swarmBase(sessionId)}/messages`, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(payload),
  });
  return parseJsonOrThrow<{ message: SwarmMessageRecord; replayed: boolean }>(res);
}

export async function stopSwarmMember(
  sessionId: string,
  memberId: string,
): Promise<{ member: SwarmMemberRecord }> {
  const res = await apiFetch(
    `${swarmBase(sessionId)}/members/${encodeURIComponent(memberId)}/stop`,
    { method: "POST" },
  );
  return parseJsonOrThrow<{ member: SwarmMemberRecord }>(res);
}

export async function resumeSwarmMember(
  sessionId: string,
  memberId: string,
): Promise<{ member: SwarmMemberRecord }> {
  const res = await apiFetch(
    `${swarmBase(sessionId)}/members/${encodeURIComponent(memberId)}/resume`,
    { method: "POST" },
  );
  return parseJsonOrThrow<{ member: SwarmMemberRecord }>(res);
}

export async function killSwarmMember(
  sessionId: string,
  memberId: string,
): Promise<{ member: SwarmMemberRecord }> {
  const res = await apiFetch(
    `${swarmBase(sessionId)}/members/${encodeURIComponent(memberId)}/kill`,
    { method: "POST" },
  );
  return parseJsonOrThrow<{ member: SwarmMemberRecord }>(res);
}

export async function closeSwarm(sessionId: string): Promise<{ swarm: SwarmRecord }> {
  const res = await apiFetch(`${swarmBase(sessionId)}/close`, { method: "POST" });
  return parseJsonOrThrow<{ swarm: SwarmRecord }>(res);
}
