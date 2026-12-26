import { updatePinnedDoc } from "../pinnedDocs/library";
import { pinnedDocId } from "../pinnedDocs/model";
import { useMediaQuery } from "@mui/material";
import type React from "react";
import { useEffect, useRef, useState } from "react";
import { documentNotice } from "../documents/DocumentNotifications";
import { draftRepository } from "../documents/store";
import { haptic } from "../haptic";
import { type SessionFoldersValue, sessionFolderById } from "../sessionFolders";
import {
  displayedSessionOrder,
  dropTargetFolder,
  movedRowKey,
  projectSessionDrop,
  rowInsideFolder,
  type SessionDropProjection,
  type SessionTree,
  type SessionTreeRow,
  workspaceOrderKey,
} from "../sessionTree";
import {
  placeSessions,
  reorderSessionFolders,
  reorderSessions,
  reorderWorkspaceItems,
} from "../store";
import { type SortableDrag, useSortable } from "../useSortable";
import type { RowPlaces } from "./useMobileSessionRows";
import { type SidebarReading, useDeferredSidebarOrder } from "./useDeferredSidebarOrder";

function siblingFolders(
  order: readonly string[],
  rowByKey: ReadonlyMap<string, SessionTreeRow>,
  parent: string | null,
): string[] {
  return order.flatMap((key) => {
    const row = rowByKey.get(key);
    return row?.kind === "folder" && row.folder.parent === parent ? [row.folder.id] : [];
  });
}

export function useSessionListOrdering({
  tree,
  rowKeys: incomingRowKeys,
  rowByKey,
  sessionFolders,
  reading,
  mobileDrawer,
  listRef,
  placesRef,
  revealMovedRow,
}: {
  tree: SessionTree;
  rowKeys: string[];
  rowByKey: ReadonlyMap<string, SessionTreeRow>;
  sessionFolders: SessionFoldersValue;
  reading: SidebarReading;
  mobileDrawer: boolean;
  listRef: React.RefObject<HTMLUListElement | null>;
  placesRef?: React.RefObject<() => RowPlaces>;
  revealMovedRow: (key: string, folder: string | null) => void;
}) {
  const { order: rowKeys, allowExplicitOrder } = useDeferredSidebarOrder(
    incomingRowKeys,
    rowByKey,
    listRef,
    reading,
  );
  const applyRowOrder = (
    order: string[],
    movedKey: string | null,
    projectedFolder?: string | null,
  ): void => {
    const moved = movedKey ? rowByKey.get(movedKey) : undefined;
    if (!moved || moved.kind === "browser" || moved.kind === "empty" || moved.kind === "session-child" ||
      moved.kind === "session-child-overflow") return;
    allowExplicitOrder(order);
    if (moved.kind === "folder") {
      const { parent } = moved.folder;
      reorderSessionFolders(parent, siblingFolders(order, rowByKey, parent));
      return;
    }
    const index = order.indexOf(movedKey ?? "");
    const others = order
      .filter((key) => key !== movedKey)
      .map((key) => rowByKey.get(key))
      .filter((row): row is SessionTreeRow => row !== undefined);
    const target =
      projectedFolder !== undefined ? projectedFolder : dropTargetFolder(others, index);
    const workspaceOrder = order.flatMap((key) => {
      const row = rowByKey.get(key);
      return row?.kind === "draft" || row?.kind === "session" || row?.kind === "pinned_doc" ? [workspaceOrderKey(row)] : [];
    });
    reorderWorkspaceItems(workspaceOrder);
    if (moved.kind === "pinned_doc") {
      if ((target ?? "") !== moved.doc.sidebar_folder_id)
        void updatePinnedDoc(moved.doc.id, { promoted_to_sidebar: true, sidebar_folder_id: target ?? "" })
          .then(() => revealMovedRow(movedKey!, target))
          .catch((error: Error) => documentNotice(error.message));
      return;
    }
    if (moved.kind === "draft") {
      if (target !== moved.draft.parent_id) {
        void draftRepository()
          .document(moved.draft.id)
          .hydrate()
          .then(() =>
            draftRepository().document(moved.draft.id).change({ type: "move", parent_id: target }),
          )
          .then(() => revealMovedRow(movedKey!, target))
          .catch((error: Error) => documentNotice(error.message));
      }
      return;
    }
    const refiled = target !== (tree.folderOf.get(moved.session.id) ?? null);
    if (refiled) {
      placeSessions([moved.session.id], target);
      revealMovedRow(moved.session.id, target);
    }
    const reordered = order.some((key, i) => key !== rowKeys[i]);
    if (!reordered) return;
    const sessionOrder = order
      .map((key) => rowByKey.get(key))
      .filter((row): row is SessionTreeRow & { kind: "session" } => row?.kind === "session")
      .map((row) => row.session.id);
    reorderSessions(displayedSessionOrder(sessionOrder));
  };

  const applyRowOrderRef = useRef(applyRowOrder);
  applyRowOrderRef.current = applyRowOrder;

  const finePointer = useMediaQuery("(pointer: fine) and (hover: hover)");
  const indentPx = finePointer || mobileDrawer ? 16 : 20;
  const [dragIndentPx, setDragIndentPx] = useState(0);

  const projectDrag = (drag: SortableDrag): SessionDropProjection | null => {
    const dragged = rowByKey.get(drag.id);
    if (dragged?.kind !== "session" && dragged?.kind !== "draft" && dragged?.kind !== "pinned_doc") return null;
    const others = rowKeys.flatMap((key) => {
      const row = rowByKey.get(key);
      return row && key !== drag.id ? [row] : [];
    });
    return projectSessionDrop(others, drag.targetIndex, dragged.depth, drag.depthSteps);
  };

  const sortable = useSortable({
    ids: rowKeys,
    itemDrop: (id) => id.startsWith("draft:") || !!pinnedDocId(id),
    onReorder: (order): void =>
      applyRowOrder(order, sortable.draggingId ?? movedRowKey(rowKeys, order)),
    onDrop: (order, drag): void => {
      const dragged = rowByKey.get(drag.id);
      if (dragged?.kind === "session-child" || dragged?.kind === "session-child-overflow") return;
      const over = drag.overId ? rowByKey.get(drag.overId) : undefined;
      if ((drag.id.startsWith("draft:") || pinnedDocId(drag.id)) && over?.kind === "folder") { applyRowOrder(order, drag.id, over.folder.id); return; }
      const projection = projectDrag(drag);
      applyRowOrder(order, drag.id, projection ? projection.folder : undefined);
    },
    scrollContainer: () => listRef.current,
    places: () => placesRef?.current(),
    horizontalStep: indentPx + 12,
    dragOffsetX: dragIndentPx,
    optimisticReorder: false,
  });

  const dropProjection = sortable.drag ? projectDrag(sortable.drag) : null;
  const draggedDepth = sortable.drag ? (rowByKey.get(sortable.drag.id)?.depth ?? 0) : 0;
  const nextDragIndentPx = dropProjection ? (dropProjection.depth - draggedDepth) * indentPx : 0;

  useEffect(() => {
    setDragIndentPx(nextDragIndentPx);
    if (sortable.drag) haptic(8);
  }, [nextDragIndentPx, dropProjection?.folder]);

  const dropFolder = dropProjection?.folder;
  const dropFolderName = (dropFolder && sessionFolderById(sessionFolders, dropFolder)?.name) || null;

  const dropHighlight = (row: SessionTreeRow, key: string): "header" | "body" | null => {
    const target = dropProjection?.folder;
    if (!target || key === sortable.drag?.id) return null;
    if (row.kind === "folder" && row.folder.id === target) return "header";
    return rowInsideFolder(row, target, sessionFolders) ? "body" : null;
  };

  return {
    applyRowOrderRef,
    sortable,
    dropFolderName,
    dropHighlight,
  };
}
