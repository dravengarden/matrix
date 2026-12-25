// Owner inputs a parent's delegated executors wait on (design D11.3). The
// parent's watch list carries them; the owner answers them from the parent
// exactly as from the child's own surfaces, so every answer here addresses the
// child session. Pure: no React, store or transport.

import type { PeerWatch } from "../api/peerWatchesApi";
import type { CallApproval, CallApprovalDecision } from "../callApproval";
import { callApprovalDecisions } from "../callApproval";
import type { ChildPendingInput, SessionChildRelation, PeerWatchInput, PeerWatchInputOption } from "../protocol";

export type CallApprovalInput = Extract<PeerWatchInput, { kind: "call_approval" }>;

export interface DelegatedInput {
  /** `<child>:<request_id>`: the value a push notification's `#input=` names. */
  key: string;
  /** How the parent names the executor: its task id, else its title. */
  task: string;
  relation?: SessionChildRelation;
  input: PeerWatchInput;
}

export interface DelegatedChoice {
  /** The child's option id (permission/question) or call decision. */
  id: string;
  label: string;
  reject: boolean;
}

export function delegatedInputKey(child: string, requestId: string): string {
  return `${child}:${requestId}`;
}

export function delegatedTaskLabel(
  watch: Pick<PeerWatch, "target" | "task_id">,
  titles?: ReadonlyMap<string, string>,
): string {
  return watch.task_id || titles?.get(watch.target) || watch.target;
}

/** Every pending input once, in watch order. A target can carry several
 *  watches (a queued follow-up repeats the same inputs), and a refreshed call
 *  prompt may still show its older revision on another watch: the newest
 *  revision of a child's call prompt wins. */
export function delegatedInputs(
  watches: readonly PeerWatch[],
  titles?: ReadonlyMap<string, string>,
  childInputs: readonly ChildPendingInput[] = [],
): DelegatedInput[] {
  const rows: DelegatedInput[] = [];
  const index = new Map<string, number>();
  const entries: ChildPendingInput[] = [
    ...watches.flatMap((watch) => (watch.inputs ?? []).map((input): ChildPendingInput => ({
      child: input.child, task: delegatedTaskLabel(watch, titles), relation: "delegation", input,
    }))),
    ...childInputs,
  ];
  for (const { input, task, relation } of entries) {
    const identity = input.kind === "call_approval"
      ? `${input.child}\u0000call_approval`
      : `${input.child}\u0000${input.kind}\u0000${input.request_id}`;
    const entry: DelegatedInput = { key: delegatedInputKey(input.child, input.request_id), task, relation, input };
    const at = index.get(identity);
    if (at === undefined) {
      index.set(identity, rows.length);
      rows.push(entry);
    } else {
      const known = rows[at]!;
      if (input.kind === "call_approval" && known.input.kind === "call_approval" &&
        input.prompt_revision < known.input.prompt_revision) {
        rows[at] = { ...known, task, relation };
      } else {
        rows[at] = entry;
      }
    }
  }
  return rows;
}

/** "2 sub-tasks need your input": counts executors, not requests. */
export function delegatedInputsHeadline(inputs: readonly DelegatedInput[]): string {
  const tasks = new Set(inputs.map((entry) => entry.input.child)).size;
  return tasks === 1
    ? "1 sub-task needs your input"
    : `${String(tasks)} sub-tasks need your input`;
}

export function delegatedInputKindLabel(input: PeerWatchInput): string {
  if (input.kind === "question") return "Answer needed";
  if (input.kind === "call_approval") return "Call approval needed";
  return "Permission required";
}

/** The request's detail below its title: the summary's argument line(s).
 *  The summary repeats the title as its first line. */
export function delegatedInputDetail(input: PeerWatchInput): string | null {
  if (input.kind === "call_approval") return null;
  const lines = input.summary.split("\n");
  const rest = (lines[0] === input.title ? lines.slice(1) : lines).join("\n").trim();
  return rest && rest !== input.title ? rest : null;
}

/** The child's overlay offers the agent's options; the parent names them by
 *  what they do. "Allow for this task" only when the request has an always
 *  option. Options of unknown kinds keep the agent's own labels. An evicted
 *  request without options offers no invented choice (Open task answers it). */
export function delegatedPermissionChoices(
  options: readonly PeerWatchInputOption[],
): DelegatedChoice[] {
  const kind = (option: PeerWatchInputOption): string => option.kind.toLowerCase();
  const once = options.find((option) => kind(option) === "allow_once");
  const always = options.find((option) => kind(option) === "allow_always");
  const deny = options.find((option) => kind(option) === "reject_once") ??
    options.find((option) => kind(option).startsWith("reject"));
  if (!once && !always && !deny) {
    return options.map((option) => ({
      id: option.id,
      label: option.label,
      reject: kind(option).startsWith("reject"),
    }));
  }
  return [
    ...(once ? [{ id: once.id, label: "Allow once", reject: false }] : []),
    ...(always ? [{ id: always.id, label: "Allow for this task", reject: false }] : []),
    ...(deny ? [{ id: deny.id, label: "Deny", reject: true }] : []),
  ];
}

/** The child's aggregate call prompt as its own overlay received it: the
 *  answer binds exactly these request ids at this revision. */
export function delegatedCallApproval(input: CallApprovalInput): CallApproval {
  return {
    schema: 1,
    caller: input.child,
    reason: input.reason,
    requests: Math.max(1, input.request_ids.length),
    agents: [...new Set(input.items.map((item) => item.agent))],
    items: input.items,
    request_ids: input.request_ids,
    prompt_revision: input.prompt_revision,
    // The watch list is live; the row leaves when the child stops asking.
    ttl_ms: 60_000,
  };
}

export function delegatedCallChoices(input: CallApprovalInput): (DelegatedChoice & {
  id: CallApprovalDecision;
})[] {
  const approval = delegatedCallApproval(input);
  return callApprovalDecisions(approval).map((decision) => ({
    id: decision,
    label: decision === "once"
      ? approval.requests === 1 ? "Allow once" : "Allow these calls"
      : decision === "session"
      ? "Allow for this task"
      : approval.reason === "launch_waiting" ? "Cancel" : "Deny",
    reject: decision === "decline",
  }));
}

/** Whether `entry` is the row a `#input=<child>:<request>` fragment names.
 *  A call prompt is one row for all of its requests. */
export function matchesInputTarget(
  entry: DelegatedInput,
  target: { child: string; request: string },
): boolean {
  const { input } = entry;
  if (input.child !== target.child) return false;
  return input.request_id === target.request ||
    (input.kind === "call_approval" && input.request_ids.includes(target.request));
}

/** Names the rows on screen. Any change can slide another row's answers under
 * a pointer, so the rows are one identity. */
export function delegatedInputsIdentity(inputs: readonly DelegatedInput[]): string {
  return JSON.stringify(
    inputs.map(({ input, key }) => (input.kind === "call_approval" ? [key, input.request_ids] : key)),
  );
}
