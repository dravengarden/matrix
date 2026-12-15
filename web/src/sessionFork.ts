import type { AgentSelection } from "./api/agents";
import { apiFetch, apiParseJson, apiFetchText } from "./api/httpClient";
import { projectConfigOptions } from "./configOptionProjection";
import type { ConfigOption, MachineSummary, SessionMeta } from "./protocol";

/** Providers whose adapter fork Matrix verified; the server enforces the same. */
const FORKABLE_PROVIDERS = new Set(["claude-code", "codex"]);

export type SessionForkFetch = (
  input: string,
  init: RequestInit,
) => Promise<Response>;

export class ForkSessionError extends Error {
  readonly status: number;
  readonly definitiveUnsupported: boolean;
  constructor(message: string, status: number, definitiveUnsupported: boolean) {
    super(message);
    this.name = "ForkSessionError";
    this.status = status;
    this.definitiveUnsupported = definitiveUnsupported;
  }
}

export interface SessionForkReceipt {
  session_id: string;
  session?: SessionMeta | null;
}

/** How the session menu offers Fork, or `null` to hide it. */
export function forkAvailability(
  session: Pick<SessionMeta, "provider" | "status" | "machine_id" | "system">,
  machines: readonly Pick<MachineSummary, "id" | "capabilities">[],
): "ready" | "busy" | null {
  if (session.system || !FORKABLE_PROVIDERS.has(session.provider)) return null;
  const machine = machines.find((candidate) =>
    candidate.id === session.machine_id
  );
  if (!machine?.capabilities?.native_fork) return null;
  if (session.status === "busy" || session.status === "starting") {
    return "busy";
  }
  return "ready";
}

function operationId(): string {
  return `fork-${crypto.randomUUID()}`;
}

/**
 * Create a session that natively continues `sessionId`'s conversation, up to
 * and including `messageId` (a turn-final assistant message) when given.
 * Retrying with the same `operation` returns the same destination.
 */
export async function forkSession(
  sessionId: string,
  options: {
    agent_id?: string | undefined;
    overrides?: AgentSelection["overrides"];
    messageId?: string;
    /** The newest finished turn; needs no idle source. */
    latestCompleted?: boolean;
    /** With `latestCompleted`, an earlier fork still current for that turn. */
    reuse?: string | undefined;
    operation?: string;
    /** Live options (model, reasoning, …) the copy uses instead of the inherited ones. */
    config?: Record<string, string | boolean>;
  } = {},
  fetcher: SessionForkFetch = apiFetch,
): Promise<SessionForkReceipt> {
  const response = await fetcher(
    `/api/sessions/${encodeURIComponent(sessionId)}/fork`,
    {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({
        agent_id: options.agent_id,
        overrides: options.overrides,
        operation: options.operation ?? operationId(),
        ...(options.messageId ? { message_id: options.messageId } : {}),
        ...(options.latestCompleted ? { latest_completed: true } : {}),
        ...(options.reuse ? { reuse: options.reuse } : {}),
        ...(options.config && Object.keys(options.config).length > 0
          ? { config: options.config }
          : {}),
      }),
    },
  );
  const text = await apiFetchText(response, true);
  let body: unknown = null;
  try {
    body = apiParseJson(response, text);
  } catch {
    body = null;
  }
  const record = body !== null && typeof body === "object"
    ? body as Record<string, unknown>
    : {};
  if (response.ok && typeof record.session_id === "string") {
    return {
      session_id: record.session_id,
      session: (record.session ?? null) as SessionMeta | null,
    };
  }
  const error = typeof record.error === "string" ? record.error : text.trim();
  const message = error || `Session fork failed (HTTP ${String(response.status)})`;
  const definitiveUnsupported =
    response.headers.get("x-cowboy-fork-fallback") === "unsupported" ||
    record.code === "native_fork_unsupported";
  throw new ForkSessionError(message, response.status, definitiveUnsupported);
}

/** How Duplicate copies a session: a native fork keeps the whole native
 *  conversation (same Provider and subscription, where the Machine supports
 *  it); otherwise a new agent reads the source as linked context. */
export function duplicateMode(input: {
  sourceProvider: string;
  sourceAccount: string;
  provider: string;
  account: string;
  forkAvailable: boolean;
}): "fork" | "linked" {
  return input.forkAvailable && input.provider === input.sourceProvider &&
      input.account === input.sourceAccount
    ? "fork"
    : "linked";
}

/** A copy on another subscription or Provider (or without native fork). The
 *  idempotency key makes a retried request return the same copy. */
export async function duplicateSession(
  sessionId: string,
  body: {
    agent_id?: string | undefined;
    overrides?: AgentSelection["overrides"];
    provider: string;
    provider_account_id: string;
    preset?: string | null;
    config?: Record<string, string | boolean>;
    inherit_settings?: boolean;
    before_seq?: number | undefined;
    copy_workspace?: boolean | undefined;
    include_uncommitted?: boolean | undefined;
  },
  key: string,
  fetcher: SessionForkFetch = apiFetch,
): Promise<SessionForkReceipt> {
  const response = await fetcher(
    `/api/sessions/${encodeURIComponent(sessionId)}/duplicate`,
    {
      method: "POST",
      headers: { "content-type": "application/json", "idempotency-key": key },
      body: JSON.stringify({
        operation: key,
        ...(body.agent_id ? { agent_id: body.agent_id, overrides: body.overrides } : {
          provider: body.provider,
          provider_account_id: body.provider_account_id,
          ...(body.preset ? { preset: body.preset } : {}),
        }),
        ...(body.config && Object.keys(body.config).length > 0
          ? { config: body.config }
          : {}),
        ...(body.inherit_settings === false ? { inherit_settings: false } : {}),
        ...(body.before_seq !== undefined ? { before_seq: body.before_seq } : {}),
        ...(body.copy_workspace !== undefined ? { copy_workspace: body.copy_workspace } : {}),
        ...(body.include_uncommitted !== undefined ? { include_uncommitted: body.include_uncommitted } : {}),
      }),
    },
  );
  const text = await apiFetchText(response, true);
  let record: Record<string, unknown> = {};
  try {
    const parsed: unknown = apiParseJson(response, text);
    if (parsed !== null && typeof parsed === "object") record = parsed as Record<string, unknown>;
  } catch {
    record = {};
  }
  if (response.ok && typeof record.session_id === "string") {
    return {
      session_id: record.session_id,
      session: (record.session ?? null) as SessionMeta | null,
    };
  }
  const error = typeof record.error === "string" ? record.error : text.trim();
  throw new Error(error || `Duplicate failed (HTTP ${String(response.status)})`);
}

/** The options a copy on `provider`/`provider_account_id` would offer before
 *  it exists: the target generation's signed choices with what creation
 *  would save (inherited settings and the preset) as current values. */
export async function duplicateOptions(
  sessionId: string,
  body: {
    provider: string;
    provider_account_id: string;
    machine_id?: string | null;
    runtime_machine_id?: string | null;
    cwd?: string | null;
    preset?: string | null;
    inherit_settings?: boolean;
  },
  signal?: AbortSignal,
  fetcher: SessionForkFetch = apiFetch,
): Promise<ConfigOption[]> {
  const response = await fetcher(
    `/api/sessions/${encodeURIComponent(sessionId)}/duplicate/options`,
    {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({
        provider: body.provider,
        provider_account_id: body.provider_account_id,
        ...(body.machine_id ? { machine_id: body.machine_id } : {}),
        ...(body.runtime_machine_id ? { runtime_machine_id: body.runtime_machine_id } : {}),
        ...(body.cwd ? { cwd: body.cwd } : {}),
        ...(body.preset ? { preset: body.preset } : {}),
        ...(body.inherit_settings === false ? { inherit_settings: false } : {}),
      }),
      ...(signal ? { signal } : {}),
    },
  );
  const text = await apiFetchText(response, true);
  let record: Record<string, unknown> = {};
  try {
    const parsed: unknown = apiParseJson(response, text);
    if (parsed !== null && typeof parsed === "object") record = parsed as Record<string, unknown>;
  } catch {
    record = {};
  }
  if (response.ok && Array.isArray(record.options)) {
    return projectConfigOptions(record.options);
  }
  const error = typeof record.error === "string" ? record.error : text.trim();
  throw new Error(error || `Options unavailable (HTTP ${String(response.status)})`);
}

export type PendingForkAttempt =
  | { mode: "native"; operation: string; messageId: string }
  | {
      mode: "linked";
      operation: string;
      body: {
        provider: string;
        provider_account_id: string;
        before_seq?: number;
        include_uncommitted?: boolean;
      };
    };

export async function executeForkAttempt(
  originSessionId: string,
  attempt: PendingForkAttempt,
  canLinked: boolean,
  makeLinked: () => Extract<PendingForkAttempt, { mode: "linked" }>,
  setAttempt: (next: PendingForkAttempt) => void,
): ReturnType<typeof duplicateSession> {
  if (attempt.mode === "linked") {
    return duplicateSession(originSessionId, attempt.body, attempt.operation);
  }
  try {
    return await forkSession(originSessionId, {
      messageId: attempt.messageId,
      operation: attempt.operation,
    });
  } catch (nativeErr) {
    if (!(nativeErr instanceof ForkSessionError && nativeErr.definitiveUnsupported && canLinked)) {
      throw nativeErr;
    }
    const linked = makeLinked();
    setAttempt(linked);
    return duplicateSession(originSessionId, linked.body, linked.operation);
  }
}

export async function promoteBtwSession(
  sessionId: string,
  body: { title?: string; exchanges: import("./protocol").BtwExchange[] },
  fetcher: SessionForkFetch = apiFetch,
): Promise<{ session_id: string; draft_id: string }> {
  const response = await fetcher(
    `/api/sessions/${encodeURIComponent(sessionId)}/btw/promote`,
    {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(body),
    },
  );
  const text = await apiFetchText(response, true);
  let parsed: unknown = null;
  try {
    parsed = apiParseJson(response, text);
  } catch {
    parsed = null;
  }
  const record = parsed !== null && typeof parsed === "object"
    ? parsed as Record<string, unknown>
    : {};
  if (response.status === 201 && typeof record.session_id === "string" && record.session_id &&
    typeof record.draft_id === "string" && record.draft_id) {
    return { session_id: record.session_id, draft_id: record.draft_id };
  }
  const detail = typeof record.error === "string" ? record.error : text.trim();
  throw new Error(detail || `Promotion failed (HTTP ${String(response.status)})`);
}
