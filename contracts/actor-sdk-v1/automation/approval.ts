/** Revisions of an automation and what its owner decides about them. */
import { Refusal } from "../refusal.ts";
import type { Json } from "../types.ts";
import {
  touch,
  setSchedule,
  revisionOf,
  stopAllRuns,
  samePlacement,
  remember,
  type Draft,
} from "./draft.ts";
import type { Of } from "./input.ts";
import type { Challenge, Revision } from "./draft.ts";

export function stage(draft: Draft, input: Of<"stage">): Json | Refusal {
  const { s } = draft;
  const { automation } = s;
  if (automation.state === "archived") return new Refusal("automation_archived");
  const head = automation.pending_revision_id ?? automation.active_revision_id;
  if (input.expected_head !== null && head !== input.expected_head)
    return new Refusal("agent_conflict");
  const pending = s.revisions.filter((revision) => revision.approval_status === "pending");
  if (!(pending.length < input.max_pending)) return new Refusal("quota_exceeded");
  s.revisions.push({
    ...input.revision,
    approval_status: "pending",
    revision_seq: Math.max(0, ...s.revisions.map((revision) => revision.revision_seq)) + 1,
  });
  automation.title = input.title;
  automation.description = input.description;
  automation.pending_revision_id = input.revision.id;
  automation.restage_reason = null;
  touch(automation, input.now_ms);
  remember(draft, input, "stage", { revision_id: input.revision.id }, input.now_ms);
  return null;
}

/** The pending revision that both the confirmed challenge and the caller name. */
function confirmedRevision(
  draft: Draft,
  challenge: Challenge,
  input: Of<"confirm">,
): Revision | Refusal {
  const id = input.expected_revision_id;
  if (id === null) return new Refusal("missing_expected_revision_id");
  if (challenge.revision_id !== id) return new Refusal("revision_mismatch");
  if (draft.s.automation.pending_revision_id !== id) return new Refusal("pending_revision_changed");
  const definition = input.expected_definition_digest;
  const tree = input.expected_context_tree_digest;
  if (definition === null) return new Refusal("missing_expected_definition_digest");
  if (tree === null) return new Refusal("missing_expected_context_tree_digest");
  const revision = revisionOf(draft, id);
  if (revision === undefined) return new Refusal("revision_not_found");
  if (revision.approval_status !== "pending") return new Refusal("revision_not_pending");
  if (
    !(
      [challenge.expected_definition_digest, revision.definition_digest].every(
        (digest) => digest === definition,
      ) &&
      [challenge.expected_context_tree_digest, revision.context_tree_digest].every(
        (digest) => digest === tree,
      )
    )
  )
    return new Refusal("revision_digest_changed");
  return revision;
}

function approve(draft: Draft, challenge: Challenge, input: Of<"confirm">): void | Refusal {
  const { automation, revisions } = draft.s;
  const revision = confirmedRevision(draft, challenge, input);
  if (revision instanceof Refusal) return revision;
  if (automation.restage_reason !== null) return new Refusal("revision_needs_restage");
  for (const other of revisions)
    if (other !== revision && ["approved", "pending"].includes(other.approval_status))
      other.approval_status = "superseded";
  revision.approval_status = "approved";
  revision.approved_by_user_id = input.owner_user_id;
  revision.approved_at_ms = input.now_ms;
  automation.state = "active";
  automation.circuit_open_latched = false;
  automation.active_revision_id = revision.id;
  automation.pending_revision_id = null;
  automation.consecutive_failures = 0;
  automation.schedule_anchor_ms ??= input.now_ms;
  setSchedule(automation, input.next);
}

export function confirm(draft: Draft, input: Of<"confirm">): Json | Refusal {
  const { s } = draft;
  const { automation } = s;
  const now = input.now_ms;
  if (automation.owner_user_id !== input.owner_user_id) return new Refusal("automation_not_found");
  if (automation.state === "archived") return new Refusal("automation_archived");
  const challenge = s.challenges.find((other) => other.challenge_id === input.challenge_id);
  if (challenge === undefined) return new Refusal("challenge_not_found");
  if (challenge.kind !== "challenge") return new Refusal("browser_approval_required");
  if (challenge.owner_user_id !== input.owner_user_id)
    return new Refusal("challenge_owner_mismatch");
  if (challenge.action !== input.action) return new Refusal("challenge_action_mismatch");
  if (challenge.state !== "pending") return new Refusal("challenge_already_used");
  if (!(challenge.expires_at_ms > now)) return new Refusal("challenge_expired");
  if (challenge.token_sha256 !== input.token_sha256) return new Refusal("challenge_token_invalid");
  if (challenge.browser_session_id !== input.browser_session_id)
    return new Refusal("challenge_session_mismatch");
  if (
    automation.pause_epoch !== input.expected_pause_epoch ||
    automation.pause_epoch !== challenge.expected_pause_epoch
  )
    return new Refusal("automation_state_changed");
  if (challenge.expected_state !== "" && automation.state !== challenge.expected_state)
    return new Refusal("automation_state_changed");
  if (challenge.operation_id !== "" && challenge.operation_id !== input.operation_id)
    return new Refusal("challenge_operation_mismatch");
  switch (input.action) {
    case "approve": {
      const refusal = approve(draft, challenge, input);
      if (refusal !== undefined) return refusal;
      break;
    }
    case "reject": {
      const revision = confirmedRevision(draft, challenge, input);
      if (revision instanceof Refusal) return revision;
      revision.approval_status = "rejected";
      revision.rejected_by_user_id = input.owner_user_id;
      revision.rejected_at_ms = now;
      automation.pending_revision_id = null;
      automation.restage_reason = null;
      break;
    }
    case "resume_circuit": {
      const stopped = ["paused", "circuit_open"].includes(automation.state);
      if (!(stopped || automation.circuit_open_latched))
        return new Refusal("automation_not_resumable");
      if (automation.active_revision_id === null) return new Refusal("no_active_revision");
      const active = revisionOf(draft, automation.active_revision_id);
      if (active === undefined) return new Refusal("revision_not_found");
      if (
        active.definition_digest.startsWith("v2:") &&
        challenge.expected_definition_digest !== active.definition_digest
      )
        return new Refusal("revision_mismatch");
      automation.state = "active";
      automation.circuit_open_latched = false;
      automation.consecutive_failures = 0;
      setSchedule(automation, input.next);
      break;
    }
    case "archive":
      automation.state = "archived";
      automation.pause_epoch += 1;
      automation.archived_at_ms = now;
      setSchedule(automation, null);
      stopAllRuns(draft, "automation_archived", now);
      break;
  }
  touch(automation, now);
  challenge.state = "consumed";
  challenge.consumed_at_ms = now;
  return null;
}

export function pause(draft: Draft, input: Of<"pause">): Json | Refusal {
  const { automation, revisions } = draft.s;
  if (automation.state === "archived") return new Refusal("automation_archived");
  if (input.caller !== null) {
    const id = automation.active_revision_id ?? automation.pending_revision_id;
    const revision = revisions.find((other) => other.id === id);
    if (revision === undefined) return new Refusal("cross_machine_denied");
    if (!samePlacement(input.caller, revision)) return new Refusal("cross_machine_denied");
  }
  // A pause must not open the circuit: only the browser's step-up may.
  automation.circuit_open_latched ||= automation.state === "circuit_open";
  automation.state = "paused";
  automation.pause_epoch += 1;
  setSchedule(automation, null);
  touch(automation, input.now_ms);
  stopAllRuns(draft, "automation_paused", input.now_ms);
  remember(draft, input, "pause", null, input.now_ms);
  return null;
}

/** Forget revisions that nothing refers to, and say which. */
export function prune({ s }: Draft, input: Of<"prune">): Json {
  const kept = [s.automation.active_revision_id, s.automation.pending_revision_id];
  const gone = s.revisions.filter(
    (revision) =>
      input.revision_ids.includes(revision.id) &&
      !kept.includes(revision.id) &&
      ["rejected", "superseded"].includes(revision.approval_status) &&
      !s.runs.some((run) => run.revision_id === revision.id),
  );
  s.revisions = s.revisions.filter((revision) => !gone.includes(revision));
  return gone.map((revision) => revision.id);
}

export function unstage({ s }: Draft, input: Of<"unstage">): Json {
  if (s.automation.pending_revision_id !== input.revision_id) return false;
  s.revisions = s.revisions.filter((revision) => revision.id !== input.revision_id);
  s.receipts = s.receipts.filter(
    ({ action, value }) =>
      action !== "stage" ||
      value === null ||
      typeof value !== "object" ||
      !("revision_id" in value) ||
      value["revision_id"] !== input["revision_id"],
  );
  s.automation.pending_revision_id = input.previous;
  touch(s.automation, input.now_ms);
  return true;
}
