import { isContextClear } from "../../contextBoundaries";
import { type CallApproval, callApprovalTitle, callApprovalPresetLabel } from "../../callApproval";
import { agentLabel } from "../../agentTools";
import { type InstallRequest, installTitle } from "../../installRequest";
import { type PendingPermission, pendingPermissions } from "../../deriveTailSelectors";
import { elicitationOf, hasElicitationPayload } from "../../elicitation";
import type { DelegatedInput } from "../../delegation/delegatedInputsModel";
import type { Envelope, SessionMeta } from "../../protocol";
import { sessionMachineName } from "../../sessionExecution";
import { sidebarParentId } from "../../sessions/sessionChildGroups";
import {
  type ApprovalRisk,
  classifyApprovalRisk,
  permissionRisk,
  permissionSubject,
} from "./approvalRisk";

export interface AttentionOwner {
  readonly sessionId: string;
  readonly sessionLabel: string;
  readonly provider: string;
  readonly providerVersion?: string | undefined;
  readonly providerDigest?: string | undefined;
  readonly parentId?: string | undefined;
  readonly who: string;
  readonly where: string;
}

interface AttentionBase {
  /** One incarnation of the request, for the command registry and snoozes. */
  readonly key: string;
  /** Same wire request across its timeline and peer-watch presentations. */
  readonly identity: string;
  readonly owner: AttentionOwner;
  readonly title: string;
  readonly subject: string;
  readonly risk: ApprovalRisk;
  readonly count: number;
}

export interface PermissionAttention extends AttentionBase {
  readonly kind: "permission" | "question";
  readonly item: PendingPermission;
  readonly source: "timeline" | "watch";
  readonly summaryAuthoritative?: boolean | undefined;
}

export interface CallAttention extends AttentionBase {
  readonly kind: "call";
  readonly approval: CallApproval;
  readonly source: "live" | "watch";
}

export interface UnavailableAttention extends AttentionBase {
  readonly kind: "unavailable";
}

export interface InstallAttention extends AttentionBase {
  readonly kind: "install";
  readonly card: InstallRequest;
}

export type AttentionRequest =
  | PermissionAttention
  | CallAttention
  | InstallAttention
  | UnavailableAttention;

export type OrderedAttention = AttentionRequest & {
  readonly sinceMs: number;
  readonly order: number;
};

export function attentionOwner(
  sessionId: string,
  session?: SessionMeta,
  parent?: SessionMeta,
  task?: string,
): AttentionOwner {
  const label = session?.title || task || sessionId;
  const parentId = sidebarParentId(session) ?? parent?.id;
  const parentLabel = (parent?.id === parentId ? parent?.title : undefined) || parentId;
  return {
    sessionId,
    sessionLabel: label,
    provider: session?.provider ?? "",
    providerVersion: session?.provider_version,
    providerDigest: session?.provider_generation_digest,
    parentId,
    who: parentLabel ? `${label} · child of ${parentLabel}` : label,
    where: [sessionMachineName(session), session?.workspace_name || session?.cwd]
      .filter(Boolean)
      .join(" · "),
  };
}

export function permissionIdentity(sessionId: string, requestId: string): string {
  return JSON.stringify(["permission", sessionId, requestId]);
}

export function permissionAttention(
  owner: AttentionOwner,
  item: PendingPermission,
  toolCall?: unknown,
): PermissionAttention {
  const identity = permissionIdentity(owner.sessionId, item.requestId);
  const subject =
    item.requestKind === "question" ? item.title : permissionSubject(item.title, toolCall);
  return {
    key: JSON.stringify([identity, item.seq]),
    identity,
    owner,
    kind: item.requestKind,
    item,
    source: "timeline",
    title: item.requestKind === "question" ? "Answer needed" : "Permission required",
    subject,
    risk: item.requestKind === "question" ? "write" : permissionRisk(subject, toolCall),
    count: 1,
  };
}

/** Clear fences apply even if a caller hands us a timeline that retained an
 * older request. The envelope's session_id, not the active pane or a native
 * subagent label, is the wire address for the answer. */
export function permissionsForOwner(
  owner: AttentionOwner,
  timeline: Envelope[],
): PermissionAttention[] {
  const ownTimeline = timeline.filter((event) => event.session_id === owner.sessionId);
  let start = ownTimeline.length;
  while (start > 0) {
    const event = ownTimeline[--start]!;
    if (event.kind === "update" && isContextClear(event.update.sessionUpdate)) {
      start += 1;
      break;
    }
  }
  const own = ownTimeline.slice(start);
  const tools = new Map(
    own.flatMap((event) =>
      event.kind === "permission_request" ? [[event.seq, event.tool_call] as const] : [],
    ),
  );
  return pendingPermissions(own).map((item) =>
    permissionAttention(owner, item, tools.get(item.seq)),
  );
}

export function callRevision(approval: CallApproval): string {
  return JSON.stringify([
    approval.prompt_revision ?? null,
    approval.request_ids ?? null,
    // A legacy aggregate has no revision; bind the wording that was shown.
    // Refreshes that only extend the TTL do not advance the identity.
    approval.reason,
    approval.requests,
    ...(approval.prompt_revision === undefined ? [approval.agents, approval.items] : []),
  ]);
}

export function callAttention(owner: AttentionOwner, approval: CallApproval): CallAttention {
  const identity = JSON.stringify(["call", owner.sessionId]);
  const title = callApprovalTitle(approval);
  const subject =
    approval.items
      .map((item) =>
        [
          agentLabel(item.agent),
          callApprovalPresetLabel(item.preset),
          String(item.purpose).replaceAll("_", " "),
          item.summary,
        ]
          .filter(Boolean)
          .join(" · "),
      )
      .join("\n") || title;
  // ManagedCall's wire admits only read-only Access; image operations and
  // unknown/missing purposes are not ordinary read-only reviews. The
  // compact row is allowed only when the full presented batch is described.
  const readOnly =
    approval.items.length === approval.requests &&
    approval.items.length > 0 &&
    approval.items.every((item) => ["review", "design_review", "analysis"].includes(item.purpose));
  return {
    key: JSON.stringify([identity, callRevision(approval)]),
    identity,
    owner,
    kind: "call",
    source: "live",
    approval,
    title,
    subject,
    risk:
      classifyApprovalRisk(subject) === "production" ? "production" : readOnly ? "read" : "write",
    count: 1,
  };
}

export function installAttention(owner: AttentionOwner, card: InstallRequest): InstallAttention {
  const identity = JSON.stringify(["install", card.session, card.operation]);
  return {
    key: JSON.stringify([identity, card.binding]),
    identity,
    owner,
    kind: "install",
    card,
    title: "Extension requested",
    subject: installTitle(card),
    risk: "write",
    count: 1,
  };
}

export function attentionFromDelegatedQuestion(
  owner: AttentionOwner,
  entry: DelegatedInput,
): PermissionAttention | null {
  const input = entry.input;
  if (input.kind !== "question" || input.child !== owner.sessionId) return null;
  const payload =
    input.elicitation === undefined ? null : { _cowboy: { elicitation: input.elicitation } };
  const elicitation = payload ? elicitationOf(payload) : null;
  const item: PendingPermission = {
    seq: input.seq ?? -1,
    requestId: input.request_id,
    requestKind: "question",
    title: input.summary || input.title,
    options: input.options.map((option) => ({
      optionId: option.id,
      name: option.label,
      kind: option.kind,
    })),
    elicitation,
    invalidElicitation: payload !== null && elicitation === null && hasElicitationPayload(payload),
  };
  const request = permissionAttention(owner, item);
  return {
    ...request,
    key: JSON.stringify([
      request.identity,
      "watch",
      input.options,
      input.elicitation,
      input.summary,
    ]),
    source: "watch",
  };
}

export function unavailableAttention(owner: AttentionOwner, count: number): UnavailableAttention {
  const key = JSON.stringify(["unavailable", owner.sessionId]);
  return {
    key,
    identity: key,
    owner,
    count,
    kind: "unavailable",
    title: "Input needed",
    subject: "Waiting for the session's request details",
    risk: "write",
  };
}

/** Requests whose details are in the transcript. An extension brings its own. */
export function sessionAttentionCount(session: SessionMeta): number {
  const attention = session.attention;
  const all = (attention?.approvals ?? 0) + (attention?.questions ?? 0) + (attention?.other ?? 0);
  return all - (attention?.installs ?? 0);
}

export function sessionCanWait(session: SessionMeta): boolean {
  return (
    !session.closing &&
    session.trashed_at_ms === undefined &&
    session.status !== "exited" &&
    session.status !== "crashed" &&
    session.status !== "interrupted"
  );
}
