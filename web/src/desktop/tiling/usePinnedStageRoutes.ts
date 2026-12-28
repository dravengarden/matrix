import { useCallback, useRef } from "react";
import type { PinnedDocHost } from "../../pinnedDocs/hostContext";
import { migrateAnnotationsToDocId, type ReadingMode } from "../docReview/annotations";
import { knownPinnedDoc, pinDocument } from "../../pinnedDocs/library";
import { documentNotice } from "../../documents/DocumentNotifications";
import { followFileLink } from "../../service/fileLinks";
import { desktopCompositionActive } from "../commands/keyIntent";
import { setReviewContextChoice } from "../review/desktopReviewContextChoice";
import type { WorkPaneTab } from "../stage/tilingStore";
import type { DesktopStageController } from "./useDesktopStageController";
import { useDesktopStage } from "./stageContext";
import { pinnedReviewTab, sessionAvailable } from "./stageModel";
import { useDesktopAttention } from "../attention";
import { pinnedDocKey } from "../../pinnedDocs/model";
import { isWorkspaceOpenRef, type WorkspaceOpenRef } from "../../widgets/widgetDocument";

export function showSessionReview(
  stage: DesktopStageController,
  sessionId: string,
  tab: WorkPaneTab,
) {
  if (!stage.root || !sessionAvailable(stage.fleet.get().get(sessionId))) return;
  stage.nav.openReviewHere(stage.root.id, sessionId, tab);
}

/** A session's review opened from that session's own surfaces replaces the
 * focused pane's tab in the current view; the Prompt stays bound to it. */
export function showSessionReviewInPlace(
  stage: DesktopStageController,
  sessionId: string,
  tab: WorkPaneTab,
) {
  if (!stage.root || !sessionAvailable(stage.fleet.get().get(sessionId))) return;
  void stage.nav
    .openReviewInSession(sessionId, tab)
    .catch((error: Error) => documentNotice(error.message));
}

export function openStageRef(
  stage: DesktopStageController,
  sessionId: string,
  ref: WorkspaceOpenRef,
  mode?: ReadingMode,
) {
  if (desktopCompositionActive() || !isWorkspaceOpenRef(ref)) return;
  if (ref.kind === "pinned_doc") {
    // A review opened from a session stays in that session's view, in the
    // focused pane with the Prompt still bound to the session, never a split.
    // Only a sidebar Doc row selects the standalone Doc workspace item.
    // A document owned by another session opens in that session's view; an
    // archived or unknown owner falls back to the standalone Doc reader.
    const owner = knownPinnedDoc(ref.doc_id)?.session_id ?? sessionId;
    if (stage.root && sessionAvailable(stage.fleet.get().get(owner)))
      showSessionReviewInPlace(
        stage,
        owner,
        pinnedReviewTab(ref.doc_id, owner, mode ?? "en", mode ? Date.now() : undefined),
      );
    else if (stage.root) stage.nav.openPinnedDocHere(stage.root.id, sessionId, ref.doc_id, mode);
    return;
  }
  // Workspace file refs (Markdown reader or Code Review) opened from a
  // session's own surfaces also stay in its current view: a tab of the
  // focused pane, never a split. Only explicit Open beside splits.
  if (/\.md$/i.test(ref.path)) {
    showSessionReviewInPlace(stage, sessionId, {
      id: `doc:${sessionId}:${ref.path}`,
      surface: { kind: "doc", sessionId, itemId: ref.path },
    });
    return;
  }
  // Code Review's controller is bound to the top-level worktree. A child
  // file opens in its own worktree, never in Main's ambient review context.
  setReviewContextChoice(sessionId, `session::${sessionId}`);
  const tab: WorkPaneTab = {
    id: "review",
    surface: {
      kind: "review",
      sourceRequest: Date.now(),
      sessionId,
      itemId: `file:${ref.path}`,
      ...(ref.line !== undefined ? { line: ref.line } : {}),
    },
  };
  if (stage.root) showSessionReviewInPlace(stage, sessionId, tab);
  else
    void stage.nav
      .openWithSession(sessionId, tab)
      .catch((error: Error) => documentNotice(error.message));
}

/** Same Move pick owner as Sessions. An explicit doc identity takes priority
 * over the sidebar cursor and permits promoting a not-yet-filed doc. */
export function movePinnedDocInStage(stage: DesktopStageController, id: string) {
  if (desktopCompositionActive()) return;
  const doc = knownPinnedDoc(id);
  if (!doc || doc.trashed_at_ms != null) return;
  stage.revealSidebar("workspace");
  document.querySelector("[data-desktop-region='sessions.list'] ul")?.dispatchEvent(
    new CustomEvent("cowboy:desktop-folders", {
      cancelable: true,
      detail: { action: "move", row: pinnedDocKey(id) },
    }),
  );
}

export function usePinnedStageRoutes(sessionId: string): PinnedDocHost {
  const stage = useDesktopStage();
  const attention = useDesktopAttention();
  const live = useRef({ stage, attention });
  live.current = { stage, attention };
  const open = useCallback<PinnedDocHost["open"]>(
    (ref, mode) => {
      live.current.attention?.cancelAutoReturn();
      openStageRef(live.current.stage, sessionId, ref, mode);
    },
    [sessionId],
  );
  const openLink = useCallback(
    (href: string) => followFileLink(sessionId, href, open, documentNotice),
    [sessionId, open],
  );
  const pinMessage = useCallback(
    async (messageId: string, legacyPath?: string) => {
      const rootKey = live.current.stage.rootKey;
      const detail = await pinDocument(sessionId, {
        source_kind: "session_message",
        message_id: messageId,
      });
      if (legacyPath) migrateAnnotationsToDocId(sessionId, legacyPath, detail.doc.id);
      // Completion belongs to this reader. A later user navigation must not
      // silently switch the new workspace back to the pin's original one.
      if (live.current.stage.rootKey === rootKey)
        open({ kind: "pinned_doc", doc_id: detail.doc.id });
    },
    [sessionId, open],
  );
  return { open, openLink, pinMessage };
}
