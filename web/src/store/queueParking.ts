import { joinedSession } from "../joinedSession";
import { isContextClear } from "../contextBoundaries";
import { deliveryDiagnostic } from "../deliveryUiTelemetry";
import {
  type DeliveryStatus,
  hasRecoveryDraftForSend,
  lateEchoRetiresRecoveryDraft,
  recoveredSendId,
  recoveryDraftCmid,
  recoveryPromptBlocks,
  sameRecoveryContent,
  unconfirmedSendDisposition,
} from "../localFirstDelivery.ts";
import { reportClientLog } from "../observability";
import { parkStaleEditOnce } from "../pendingEditRecovery";
import { type Envelope } from "../protocol";
import { promptEchoText } from "../sendImagePreviews";
import { isTurnActivityUpdate } from "../turnWaiting.ts";
import { CHAT_CREATION_MUTATORS, type QueuedMessage } from "./types";
import {
  notify,
  currentTurnRequests,
  olderFailedByNewCmid,
  parkedSends,
  qClients,
  qFailure,
  qStatus,
  recoveringFailedSends,
  recoveryAfterPrompt,
  retiringRecoveryDrafts,
  rt,
  setState,
} from "./state";
import { hydrateSession } from "./history";

/** A prompt whose session was deleted has no surface left to show it on. Park
 * its content in the session the user is looking at, then retire the orphan. */
export async function rescueOrphanedDelivery(
  orphanSessionId: string,
  mutation: { id: string; args: unknown },
): Promise<void> {
  const row = (mutation.args as { row?: QueuedMessage }).row;
  const home = rt.openedSessionId;
  try {
    if (
      row !== undefined &&
      home !== undefined &&
      home !== orphanSessionId &&
      rt.state.sessions.some((session) => session.id === home) &&
      (row.text.trim() !== "" || row.attachments.length > 0)
    ) {
      // Persist the replacement first: if this write fails the orphan stays
      // held as the recovery source instead of being discarded.
      await rt.ops.qAdd("drafts", home, row.text, row.attachments, { origin: "composer" });
      await rt.ops.discardQueued(orphanSessionId, mutation.id);
      deliveryDiagnostic(
        "queue",
        orphanSessionId,
        "anomaly.orphan_rescued",
        { op_id: mutation.id },
        "anomaly",
      );
      notify("A message for a deleted session was moved to this session's drafts.", "warning");
      return;
    }
    if (row === undefined) {
      // A move or edit of a row in a session that no longer exists has nothing
      // left to act on and no content of its own to keep.
      await rt.ops.discardQueued(orphanSessionId, mutation.id);
    }
  } catch (error) {
    console.warn("orphaned delivery rescue failed", error);
  }
}

/** A replayed edit or removal whose row already left the queue or drafts
 * (docs/offline-first-sync.md, conflict 5). An edit keeps its text as a new
 * draft; a removal has nothing left to do. Either way the mutation retires. */
export async function settleStaleRowMutation(
  sessionId: string,
  mutation: { id: string; name: string; args: unknown },
): Promise<void> {
  const args = mutation.args as { id?: string; row?: QueuedMessage };
  const row = args.row;
  const edit = mutation.name === "editQueue" || mutation.name === "editDraft";
  const kept = edit && row !== undefined && (row.text.trim() !== "" || row.attachments.length > 0);
  try {
    if (kept) {
      deliveryDiagnostic(
        "queue",
        sessionId,
        "anomaly.parked_stale_edit",
        { op_id: mutation.id },
        "anomaly",
      );
      const kind = mutation.name === "editQueue" ? "queued" : "draft";
      await parkStaleEditOnce(
        sessionId,
        kind,
        args.id ?? row.id,
        row.text,
        row.attachments,
        rt.state.drafts.get(sessionId) ?? [],
        (qClients.get(sessionId)?.pending() ?? []).map((m) => m.id),
        (cmid) =>
          rt.ops.qAdd("drafts", sessionId, row.text, row.attachments, { origin: "composer", cmid }),
      );
    }
    await rt.ops.discardQueued(sessionId, mutation.id);
    if (mutation.name === "editQueue" || mutation.name === "removeQueue") {
      notify(
        kept
          ? "That message was already sent. Your edit is saved as a draft."
          : "That message was already sent.",
        "warning",
      );
    } else if (kept) {
      notify("That draft no longer exists. Your edit is saved as a new draft.", "warning");
    }
  } catch (error) {
    console.warn("stale row settlement failed", error);
  }
}

export function observeRecoveredSend(env: Envelope): void {
  if (env.kind === "update" && env.update.sessionUpdate === "user_message_chunk") {
    if (env.cmid === undefined) return;
    retireEchoedRecoveryDrafts(env.session_id, [env]);
    const pending = qClients.get(env.session_id)?.pending() ?? [];
    const index = pending.findIndex(
      (mutation) =>
        mutation.id === env.cmid ||
        (mutation.args as { row?: QueuedMessage }).row?.cmid === env.cmid,
    );
    const captured = olderFailedByNewCmid.get(env.cmid);
    olderFailedByNewCmid.delete(env.cmid);
    const localBubble = rt.state.optimisticMessages
      .get(env.session_id)
      ?.some((row) => row.cmid === env.cmid);
    // Other devices' prompts cannot resolve this device's failed sends.
    if (index < 0 && captured === undefined && !localBubble) {
      recoveryAfterPrompt.delete(env.session_id);
      return;
    }
    const older =
      captured ??
      pending
        .slice(0, Math.max(0, index))
        .filter(
          (mutation) =>
            CHAT_CREATION_MUTATORS.has(mutation.name) && qStatus.get(mutation.id) === "failed",
        )
        .map((mutation) => mutation.id);
    recoveryAfterPrompt.set(env.session_id, older);
    return;
  }
  const older = recoveryAfterPrompt.get(env.session_id);
  if (older === undefined) return;
  const working =
    env.kind === "permission_request" ||
    (env.kind === "update" &&
      env.update.sessionUpdate !== "user_message_chunk" &&
      isTurnActivityUpdate(env.update.sessionUpdate) &&
      !isContextClear(env.update.sessionUpdate));
  if (working) {
    recoveryAfterPrompt.delete(env.session_id);
    if (rt.state.lastError?.sessionId === env.session_id) {
      const next = { ...rt.state };
      delete next.lastError;
      setState(next);
    }
    for (const id of older) {
      void saveRecoveredSendAsDraft(env.session_id, id).catch(() => {
        reportClientLog(
          "warn",
          "failed_send_recovery_deferred",
          "Earlier unconfirmed message remains available",
          { session_id: env.session_id },
        );
      });
    }
  } else if (
    env.kind === "turn_end" ||
    (env.kind === "lifecycle" && (env.status === "crashed" || env.status === "interrupted"))
  )
    recoveryAfterPrompt.delete(env.session_id);
}

export async function saveRecoveredSendAsDraft(sessionId: string, id: string, explicitNative = false): Promise<boolean> {
  const key = `${sessionId}:${id}`;
  if (recoveringFailedSends.has(key)) return false;
  const pending = qClients
    .get(sessionId)
    ?.pending()
    .find((mutation) => mutation.id === id);
  const row = (pending?.args as { row?: QueuedMessage } | undefined)?.row;
  if (pending === undefined || row === undefined || qStatus.get(id) !== "failed") return false;
  // Native delivery is never auto-parked. An explicit decision can keep a
  // composer message, but cannot duplicate a server-reserved source row.
  if (row.currentTurn && (!explicitNative || row.nativeConsumeSource || currentTurnRequests.has(id))) return false;
  recoveringFailedSends.add(key);
  try {
    // Save first, then retire the old retry obligation. This never submits the
    // old content to the agent and a storage failure leaves the source intact.
    const cmid = recoveryDraftCmid(id);
    const client = qClients.get(sessionId);
    const visible = client?.get().drafts ?? [];
    // Match deterministic local copies by identity. Anonymous recovery rows
    // must come from the unchanged service value: an optimistic edit can still
    // carry the old rawContent blocks even though its text now differs.
    const existing =
      visible.some((draft) => draft.cmid === cmid) ||
      (!row.currentTurn && hasRecoveryDraftForSend(
        (client?.baseValue().drafts ?? []).filter((draft) => visible.includes(draft)),
        id,
        row,
      ));
    const reason = joinedSession(sessionId) && qFailure.get(id);
    if (!existing)
      await rt.ops.qAdd("drafts", sessionId, row.text, row.attachments, {
        origin: "composer",
        cmid,
        ...(reason && { retainedReason: reason }),
      });
    else await client?.flush();
    await rt.ops.discardQueued(sessionId, id);
    if (row.cmid !== undefined) {
      rt.ops.patchMessage(sessionId, row.cmid, "drop");
      if (
        qClients
          .get(sessionId)
          ?.get()
          .drafts.some((draft) => draft.cmid === cmid)
      ) {
        parkedSends.set(row.cmid, {
          sessionId,
          draftCmid: cmid,
          text: row.text,
          attachments: row.attachments.length,
          blocks: recoveryPromptBlocks(row),
        });
        retireEchoedRecoveryDrafts(sessionId, rt.state.timelines.get(sessionId) ?? []);
      }
    }
    return true;
  } finally {
    recoveringFailedSends.delete(key);
  }
}

/** Park a send whose deadline ended in this session's drafts when its
 * disposition says so; anything else keeps the held red row. A failed park
 * leaves the held row in place, so the content is never lost. */
export function parkUnconfirmedSend(sessionId: string, id: string, phase: DeliveryStatus): void {
  const mutation = qClients
    .get(sessionId)
    ?.pending()
    .find((m) => m.id === id);
  if (mutation === undefined) return;
  if ((mutation.args as { row?: QueuedMessage }).row?.currentTurn) return;
  const refused = qFailure.has(id);
  if (unconfirmedSendDisposition({ mutation: mutation.name, phase, refused }) !== "draft") return;
  // The live stream may have missed the echo (a resumed zombie socket, a
  // reload). The session snapshot confirms an accepted prompt, which retires
  // the mutation so nothing below parks or announces it.
  void hydrateSession(sessionId)
    .catch(() => undefined)
    .then(() => saveRecoveredSendAsDraft(sessionId, id))
    .then((parked) => {
      if (!parked) return;
      deliveryDiagnostic("delivery", sessionId, "anomaly.parked", { cmid: id, phase }, "anomaly");
      reportClientLog("info", "unconfirmed_send_parked", "Unconfirmed message saved to drafts", {
        session_id: sessionId,
        mutation_id: id,
        phase,
      });
      notify(joinedSession(sessionId)
        ? "Not confirmed. Text kept below."
        : "Message wasn't delivered. Saved to drafts.", "info");
    })
    .catch((error: unknown) => {
      reportClientLog("warn", "unconfirmed_send_park_failed", error, {
        session_id: sessionId,
        mutation_id: id,
      });
    });
}

export function retireEchoedRecoveryDrafts(sessionId: string, events: readonly Envelope[]): void {
  const drafts = qClients.get(sessionId)?.get().drafts ?? [];
  for (const [id, evidence] of parkedSends) {
    if (evidence.sessionId === sessionId && !drafts.some((draft) => draft.cmid === evidence.draftCmid)) parkedSends.delete(id);
  }
  for (const draft of drafts) {
    const sendId = draft.cmid === undefined ? null : recoveredSendId(draft.cmid);
    // An optimistic local draft has no server id to remove. Wait for the
    // queue patch and preserve the parking evidence until it materializes.
    if (sendId === null || draft.id.startsWith("opt-") || draft.status !== undefined ||
      retiringRecoveryDrafts.has(draft.id)) continue;
    const echo = promptEchoText(events, sendId);
    if (echo === undefined) continue;
    const parked = parkedSends.get(sendId);
    const unchanged =
      parked === undefined
        // After reload there is no exact captured attachment evidence.
        // A text match or equal attachment count cannot prove an edited
        // draft still contains the original bytes.
        ? draft.attachments.length === 0 && draft.text === echo
        : lateEchoRetiresRecoveryDraft(parked, draft) &&
          sameRecoveryContent(parked.blocks, recoveryPromptBlocks(draft));
    if (!unchanged) continue;
    retiringRecoveryDrafts.add(draft.id);
    reportClientLog(
      "info",
      "parked_draft_retired",
      "Parked message was delivered; duplicate draft removed",
      {
        session_id: sessionId,
        mutation_id: sendId,
      },
    );
    void rt.ops
      .removeDraft(sessionId, draft.id)
      .then(() => parkedSends.delete(sendId))
      .catch((error: unknown) => {
        reportClientLog("warn", "parked_draft_retire_failed", error, {
          session_id: sessionId,
          mutation_id: sendId,
        });
      })
      .finally(() => retiringRecoveryDrafts.delete(draft.id));
  }
}
