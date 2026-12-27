import { heldReason } from "../service/serviceFunctions";
import type { DraftMetadata } from "../documents/model";
import { draftRepository } from "../documents/store";
import { joinedSession } from "../joinedSession";
import type { SessionMeta } from "../protocol";
import { productSessionSignal } from "../productSessionEnd";
import { normalizeSessionFolderName, type SessionFolder } from "../sessionFolders";
import { renameSessionAcknowledged, renameSessionFolderAcknowledged } from "../store";
import { renameController, type RenameSurface, type RenameTarget } from "./renameController";

export function requestRename(target: RenameTarget) {
  if (!productSessionSignal().aborted) renameController.open(target);
}

export function requestSessionRename(
  session: SessionMeta,
  surface: RenameSurface = "sidebar",
  anchor?: HTMLElement | null,
) {
  if (heldReason("session.rename", session.id)) return;
  requestRename({
    key: session.id,
    kind: "session",
    surface,
    anchor: anchor ?? null,
    title: session.next_title ?? session.title,
    ...(joinedSession(session.id) ? { normalize: normalizeDraftName } : {}),
    save: (title) => renameSessionAcknowledged(session.id, title),
  });
}

export function requestFolderRename(folder: SessionFolder) {
  requestRename({
    key: `folder:${folder.id}`,
    kind: "folder",
    surface: "sidebar",
    title: folder.name,
    normalize: normalizeSessionFolderName,
    save: (name) => renameSessionFolderAcknowledged(folder.id, name),
  });
}

export function normalizeDraftName(name: string): string | null {
  const title = name.trim();
  return title && [...title].length <= 160 && !/\p{Cc}/u.test(title) ? title : null;
}

export function requestDraftRename(
  draft: DraftMetadata,
  surface: RenameSurface = "sidebar",
  beforeSave?: () => Promise<void>,
  anchor?: HTMLElement | null,
) {
  requestRename({
    key: `draft:${draft.id}`,
    kind: draft.kind === "folder" ? "folder" : "draft",
    title: draft.title,
    surface,
    anchor: anchor ?? null,
    normalize: normalizeDraftName,
    save: async (title) => {
      await beforeSave?.();
      await draftRepository().document(draft.id).rename(title);
    },
  });
}
