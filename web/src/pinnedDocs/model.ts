import {
  isKnownPinnedSourceKind,
  type PinnedDocDetail,
  type PinnedDocState,
  type SessionPinnedDoc,
  type SessionPinnedDocs,
} from "../api/pinnedDocsApi";
import type { SessionFoldersValue } from "../sessionFolders";
import type { ReviewSnapshot } from "../desktop/docReview/reviewSnapshot";

export const PINNED_DOC_PREFIX = "pinned_doc:";
export const NO_PINNED_DOCS: SessionPinnedDoc[] = [];
export const EMPTY_SESSION_PINS: SessionPinnedDocs = { docs: NO_PINNED_DOCS, active_spec_id: null };

export const pinnedDocKey = (id: string) => PINNED_DOC_PREFIX + id;
export function pinnedDocId(key: string | null | undefined): string | undefined {
  return key?.startsWith(PINNED_DOC_PREFIX)
    ? key.slice(PINNED_DOC_PREFIX.length) || undefined
    : undefined;
}

export function docInTrash(doc: SessionPinnedDoc, folders: SessionFoldersValue) {
  return (
    doc.trashed_at_ms != null ||
    folders.folders.some(
      (folder) => folder.id === doc.sidebar_folder_id && folder.trashed_at_ms !== undefined,
    )
  );
}

export function liveSidebarDocs(docs: readonly SessionPinnedDoc[], folders: SessionFoldersValue) {
  return docs.filter((doc) => doc.promoted_to_sidebar && !docInTrash(doc, folders));
}

/** Workspace tabs and visits can name any pin, not just the sidebar inventory.
 * Missing metadata is unresolved; null means a direct read or removal proved
 * the doc unavailable. Resolving a tab still uses the authorized doc reader. */
export type WorkspacePinnedDocs = ReadonlyMap<string, SessionPinnedDoc | null>;

export function workspacePinnedDocAvailable(
  docs: WorkspacePinnedDocs,
  id: string,
  folders?: SessionFoldersValue,
): boolean {
  const doc = docs.get(id);
  return (
    doc === undefined ||
    (doc !== null && (folders ? !docInTrash(doc, folders) : doc.trashed_at_ms == null))
  );
}

export function activeSessionDocs(pins: SessionPinnedDocs) {
  return pins.docs.filter((doc) => doc.status === "active" && doc.trashed_at_ms == null);
}

/** Human active-spec choice (returned by the Controller) wins over other pins. */
export function preferredPin(pins: SessionPinnedDocs) {
  const docs = activeSessionDocs(pins);
  return (
    docs.find((doc) => doc.source_kind === "vasco_spec" && doc.change_id === pins.active_spec_id) ??
    (pins.active_spec_id ? undefined : docs[0])
  );
}

export function docPath(doc: SessionPinnedDoc): string {
  return (
    doc.resource_uri ?? doc.workspace_path ??
    (doc.message_id ? `reply:${doc.message_id}` : doc.draft_id ? `draft:${doc.draft_id}` : doc.id)
  );
}

export const DOC_STATE_LABELS: Record<PinnedDocState, string> = {
  live: "Live",
  unavailable: "Worktree unavailable · last snapshot",
  closed_in_git: "Closed in Git",
  removed: "Removed · last snapshot",
  deleted_draft: "Draft deleted",
  detached: "Originating session deleted",
};

export function externalResourceUrl(uri: string | null | undefined): string | undefined {
  if (!uri?.startsWith("https://")) return undefined;
  try {
    const url = new URL(uri);
    return url.username || url.password ? undefined : url.href;
  } catch {
    return undefined;
  }
}

export function matchingResourcePin(pins: SessionPinnedDocs, uri: string) {
  const docs = activeSessionDocs(pins);
  const exact = docs.find((doc) => doc.resource_uri === uri || doc.workspace_path === uri);
  if (exact) return exact;
  const normalized = uri.replace(/\/+$/, "");
  if (!normalized || normalized.includes("://")) return undefined;
  const prefix = `${normalized}/`;
  const nested = docs.filter((doc) => doc.workspace_path?.startsWith(prefix));
  return nested.length === 1 ? nested[0] : undefined;
}

export function reviewSnapshotOf(detail: PinnedDocDetail): ReviewSnapshot {
  const { doc, provenance, review_projection: proj } = detail;
  const canonicalDigest = proj?.verification.canonical_digest ?? detail.spec?.digest ?? undefined;
  const approvalAction = proj?.approval_action ?? (doc.source_kind === "plugin_resource" ? undefined : detail.spec?.approval_action ?? undefined);
  const externalUrl = doc.source_kind === "plugin_resource" ? externalResourceUrl(proj?.resource.canonical_uri ?? doc.resource_uri) : undefined;
  const resourceLabel = doc.source_kind === "plugin_resource" ? (proj?.resource.provenance.label ?? doc.resource_plugin_id ?? "Plugin resource") : undefined;
  const unknownSourceKind = !isKnownPinnedSourceKind(doc.source_kind);
  return {
    kind: doc.source_kind,
    ...(externalUrl ? { externalUrl } : {}),
    ...(resourceLabel ? { resourceLabel } : {}),
    docId: doc.id,
    title: doc.title,
    text: detail.text,
    revision: canonicalDigest ?? doc.spec_digest ?? doc.snapshot_sha,
    revisionLabel: doc.revision_label,
    status: detail.state,
    snapshotSha: doc.snapshot_sha,
    snapshotTruncated: detail.snapshot_truncated,
    ...(doc.message_id ? { messageId: doc.message_id } : {}),
    ...(detail.spec ? { spec: detail.spec } : {}),
    ...(detail.closed_in ? { closedIn: detail.closed_in } : {}),
    livingSpecTargets: detail.living_spec_targets,
    ...(proj?.lifecycle ? { lifecycle: proj.lifecycle } : {}),
    ...(canonicalDigest ? { canonicalDigest } : {}),
    ...(approvalAction ? { approvalAction } : {}),
    ...(proj ? { approvalTargetSessionId: proj.approval_target_session_id } : {}),
    ...(proj?.approval_target_reason !== undefined
      ? { approvalTargetReason: proj.approval_target_reason }
      : {}),
    ...(proj ? { delegated: proj.delegated } : {}),
    ...(proj?.delegation_task_id !== undefined ? { delegationTaskId: proj.delegation_task_id } : {}),
    ...(unknownSourceKind ? { unknownSourceKind: true } : {}),
    ...(provenance.machine_id || provenance.branch || provenance.head_sha || proj?.resource.provenance
      ? {
          provenance: {
            machine: provenance.machine_id ?? proj?.resource.provenance.machine_id ?? "Unknown machine",
            branch: provenance.branch ?? proj?.resource.provenance.branch ?? "Unknown branch",
            sha: provenance.head_sha ?? proj?.resource.provenance.head_sha ?? "Unknown commit",
            ...(proj?.resource.provenance.repo ? { repo: proj.resource.provenance.repo } : {}),
            ...(proj?.resource.provenance.label ? { label: proj.resource.provenance.label } : {}),
          },
        }
      : {}),
    ...(detail.state !== "live" && detail.diagnostic ? { error: detail.diagnostic } : {}),
  };
}
