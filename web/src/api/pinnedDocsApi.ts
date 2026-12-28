import {joinedSession} from "../joinedSession";
import {pinReply, readPin, sessionPins, unpin} from "./messagePins";
import { apiFetch, apiFetchJson } from "./httpClient";
import type { SpecFileSnapshot, SpecState } from "./specReviewApi";

export type KnownPinnedDocSourceKind =
  | "vasco_spec"
  | "workspace_file"
  | "session_message"
  | "draft_ref"
  | "plugin_resource";
export type PinnedDocSourceKind = KnownPinnedDocSourceKind | (string & {});
export type PinnedDocStatus = "active" | "unpinned";
export type PinnedDocState =
  | "live"
  | "unavailable"
  | "closed_in_git"
  | "removed"
  | "deleted_draft"
  | "detached";

export type ReviewLifecycle =
  | "live"
  | "unavailable"
  | "archived"
  | "removed"
  | "deleted_draft"
  | "detached";

export type RecognizerKind = "workspace_path" | "uri";
export type VarClass = "alnum_dash" | "hex64" | "uint" | "slug" | "repo_segment" | "host_label";
export type CompanionTokenKind = "sha256_hex64";

export type MatcherSegment =
  | { type: "literal"; value: string }
  | { type: "var"; name: string; class: VarClass; prefix?: string; suffix?: string };

export interface DeclarativeRecognizer {
  id: string;
  plugin_id: string;
  label: string;
  kind: RecognizerKind;
  scheme?: string;
  segments: MatcherSegment[];
  companion_token?: CompanionTokenKind;
}

export interface AdvertisedRecognizersResponse {
  scan_cap_bytes: number;
  recognizers: DeclarativeRecognizer[];
}

export interface ReviewPluginRef {
  id: string;
  version?: string;
  capability: string;
}

export interface ReviewProvenance {
  machine_id?: string | null;
  repo?: string | null;
  branch?: string | null;
  head_sha?: string | null;
  label: string;
}

export interface ReviewResource {
  kind: string;
  plugin?: ReviewPluginRef | null;
  canonical_uri: string;
  provenance: ReviewProvenance;
}

export interface ReviewContentMeta {
  renderer: "markdown_bilingual" | "code_diff" | "structured_card" | (string & {});
  truncated: boolean;
}

export interface ReviewVerification {
  canonical_digest?: string | null;
  derived_state?: string | null;
  approvable: boolean;
  blocked_reason?: string | null;
  baseline_ref?: string | null;
}

export interface ReviewApprovalAction {
  kind: "prompt_directive" | "relay_directive";
  summary_label: string;
  directive: string;
  zh_suffix?: string | null;
}

export interface ReviewProjection {
  owner_session_id: string | null;
  approval_target_session_id: string | null;
  approval_target_reason?: string | null;
  delegated: boolean;
  delegation_task_id?: string | null;
  resource: ReviewResource;
  lifecycle: ReviewLifecycle | (string & {});
  content: ReviewContentMeta;
  verification: ReviewVerification;
  approval_action?: ReviewApprovalAction | null;
}

export interface DelegatedChildReviews {
  session_id: string;
  title: string | null;
  workspace_name: string | null;
  delegation_task_id: string | null;
  status: string;
  approval_target_session_id: string | null;
  approval_target_reason: string | null;
  pending_feedback_count: number;
  docs: SessionPinnedDoc[];
}

export interface DelegatedReviewsResponse {
  planner_session_id: string;
  children: DelegatedChildReviews[];
}

export interface SessionPinnedDoc {
  id: string;
  owner_user_id: string;
  session_id: string | null;
  presented_by: "human" | "agent";
  status: PinnedDocStatus;
  source_kind: PinnedDocSourceKind;
  title: string;
  title_source: "controller" | "agent" | "human";
  summary: string | null;
  change_id: string | null;
  workspace_path: string | null;
  resource_plugin_id?: string | null;
  resource_kind?: string | null;
  resource_uri?: string | null;
  resource_key?: string | null;
  message_id: string | null;
  draft_id: string | null;
  machine_id: string | null;
  branch: string | null;
  worktree_head_sha: string | null;
  closed_commit_sha: string | null;
  revision_label: string;
  spec_digest: string | null;
  snapshot_sha: string;
  previous_snapshot_sha: string | null;
  promoted_to_sidebar: boolean;
  sidebar_folder_id: string;
  trashed_at_ms: number | null;
  card_id: string | null;
  card_event_seq: number | null;
  request_feedback?: boolean;
  created_at_ms: number;
  updated_at_ms: number;
}

export interface PinnedDocDetail {
  doc: SessionPinnedDoc;
  state: PinnedDocState;
  text: string;
  previous_text: string | null;
  snapshot_truncated: boolean;
  disk_changed: boolean;
  provenance: { machine_id: string | null; branch: string | null; head_sha: string | null };
  spec: SpecFileSnapshot | null;
  closed_in: string | null;
  living_spec_targets: string[];
  originating_session_status: string | null;
  diagnostic: string | null;
  review_projection?: ReviewProjection | null;
}

export interface SessionPinnedDocs {
  docs: SessionPinnedDoc[];
  active_spec_id: string | null;
  approval_target_session_id?: string | null;
  approval_target_reason?: string | null;
  delegated?: boolean;
  delegation_task_id?: string | null;
}

export interface LegacyCreatePinnedDoc {
  source_kind: PinnedDocSourceKind;
  path?: string;
  change_id?: string;
  message_id?: string;
  draft_id?: string;
  title?: string;
  revision_label?: string;
}

export type CreatePinnedDoc = LegacyCreatePinnedDoc | { source: { kind: "resource"; uri: string } };

export interface PatchPinnedDoc {
  status?: PinnedDocStatus;
  promoted_to_sidebar?: boolean;
  sidebar_folder_id?: string;
  trashed?: boolean;
}

export interface PinnedDocCard {
  kind: "_cowboy.doc_card";
  doc_id: string;
  session_id: string;
  source_kind: PinnedDocSourceKind;
  title: string;
  title_source: SessionPinnedDoc["title_source"];
  summary: string | null;
  revision_label: string;
  spec_digest: string | null;
  spec_state: SpecState | null;
  workspace_path: string | null;
  change_id: string | null;
  message_id: string | null;
  request_feedback: boolean;
  presented_by: SessionPinnedDoc["presented_by"];
}

const sessionUrl = (id: string) => `/api/sessions/${encodeURIComponent(id)}/pinned-docs`;
const docUrl = (id: string) => `/api/pinned-docs/${encodeURIComponent(id)}`;

export class PinnedDocRequestError extends Error {
  constructor(
    message: string,
    readonly status: number,
  ) {
    super(message);
  }
}

async function request<T>(url: string, init: RequestInit = {}): Promise<T> {
  const response = await apiFetch(url, { cache: "no-store", ...init });
  if (!response.ok) {
    const detail = (await apiFetchJson(response).catch(() => null)) as { error?: unknown } | null;
    throw new PinnedDocRequestError(
      typeof detail?.error === "string"
        ? detail.error
        : `Pinned document unavailable (${response.status})`,
      response.status,
    );
  }
  if (response.status === 204) return undefined as T;
  return apiFetchJson(response) as Promise<T>;
}

const KNOWN_SOURCE_KINDS = new Set<string>([
  "vasco_spec",
  "workspace_file",
  "session_message",
  "draft_ref",
  "plugin_resource",
]);
const KNOWN_STATES = new Set<string>([
  "live",
  "unavailable",
  "closed_in_git",
  "removed",
  "deleted_draft",
  "detached",
]);

export function isKnownPinnedSourceKind(kind: string): kind is KnownPinnedDocSourceKind {
  return KNOWN_SOURCE_KINDS.has(kind);
}

/** Degrade unknown future source_kind/state values safely to read-only rather
 * than rejecting the entire list or detail payload on rolling upgrades. */
export function validMetadata(doc: SessionPinnedDoc | undefined): doc is SessionPinnedDoc {
  return (
    !!doc &&
    typeof doc.id === "string" &&
    typeof doc.title === "string" &&
    (doc.session_id === null || typeof doc.session_id === "string") &&
    ["active", "unpinned"].includes(doc.status) &&
    typeof doc.source_kind === "string" &&
    doc.source_kind.length > 0 &&
    typeof doc.snapshot_sha === "string" &&
    /^[0-9a-f]{64}$/.test(doc.snapshot_sha) &&
    typeof doc.promoted_to_sidebar === "boolean" &&
    typeof doc.sidebar_folder_id === "string" &&
    (doc.trashed_at_ms === null || typeof doc.trashed_at_ms === "number")
  );
}

function checkedMetadata(doc: SessionPinnedDoc): SessionPinnedDoc {
  if (!validMetadata(doc)) throw new Error("Controller returned invalid pinned document metadata.");
  return doc;
}

export function checkedList<T extends { docs: SessionPinnedDoc[] }>(list: T): T {
  if (!list || !Array.isArray(list.docs) || !list.docs.every(validMetadata))
    throw new Error("Controller returned an invalid pinned document list.");
  return list;
}

export function checkedDetail(detail: PinnedDocDetail): PinnedDocDetail {
  if (
    !detail ||
    !validMetadata(detail.doc) ||
    typeof detail.state !== "string" ||
    !detail.state ||
    typeof detail.text !== "string" ||
    typeof detail.snapshot_truncated !== "boolean" ||
    typeof detail.disk_changed !== "boolean" ||
    !detail.provenance ||
    (detail.previous_text !== null && typeof detail.previous_text !== "string") ||
    !Array.isArray(detail.living_spec_targets)
  )
    throw new Error("Controller returned an invalid pinned document snapshot.");
  if (!KNOWN_STATES.has(detail.state)) {
    return {
      ...detail,
      state: "unavailable",
      diagnostic: detail.diagnostic ?? `Unsupported document state (${String(detail.state)})`,
    };
  }
  return detail;
}

function checkedIdentity(detail: PinnedDocDetail, id: string) {
  if (detail.doc.id !== id) throw new Error("Controller returned a different pinned document.");
  return detail;
}
function json(method: "POST" | "PATCH", body: CreatePinnedDoc | PatchPinnedDoc): RequestInit {
  return { method, headers: { "Content-Type": "application/json" }, body: JSON.stringify(body) };
}

export function fetchSessionPinnedDocs(sessionId: string, signal?: AbortSignal) {
  if(joinedSession(sessionId)) return sessionPins(sessionId,signal);
  return request<SessionPinnedDocs>(sessionUrl(sessionId), { signal: signal ?? null }).then(
    checkedList,
  );
}

export function fetchPinnedDocs(includeTrashed = false, signal?: AbortSignal) {
  return request<{ docs: SessionPinnedDoc[] }>(
    `/api/pinned-docs?include_trashed=${includeTrashed}`,
    { signal: signal ?? null },
  ).then(checkedList);
}

export function createPinnedDoc(sessionId: string, body: CreatePinnedDoc, signal?: AbortSignal) {
  if(joinedSession(sessionId)) return pinReply(sessionId,body,signal);
  return request<PinnedDocDetail>(sessionUrl(sessionId), {
    ...json("POST", body),
    signal: signal ?? null,
  }).then((value) => {
    const detail = checkedDetail(value);
    if (detail.doc.session_id !== sessionId)
      throw new Error("Controller returned a different originating session.");
    return detail;
  });
}

export function fetchPinnedDoc(id: string, signal?: AbortSignal) {
  if(id.startsWith("n-pin-")) return readPin(id,signal);
  return request<PinnedDocDetail>(docUrl(id), { signal: signal ?? null }).then((detail) =>
    checkedIdentity(checkedDetail(detail), id),
  );
}

export function reloadPinnedDoc(id: string, signal?: AbortSignal) {
  if(id.startsWith("n-pin-")) return readPin(id,signal);
  return request<PinnedDocDetail>(docUrl(id) + "/reload", {
    method: "POST",
    signal: signal ?? null,
  }).then((detail) => checkedIdentity(checkedDetail(detail), id));
}

export function patchPinnedDoc(id: string, body: PatchPinnedDoc, signal?: AbortSignal) {
  if(id.startsWith("n-pin-")) return body.status==="unpinned" ? unpin(id,signal) : Promise.reject(new Error("Only unpin is available."));
  return request<SessionPinnedDoc>(docUrl(id), {
    ...json("PATCH", body),
    signal: signal ?? null,
  }).then((doc) => {
    if (checkedMetadata(doc).id !== id)
      throw new Error("Controller returned a different pinned document.");
    return doc;
  });
}

export function deletePinnedDoc(id: string, signal?: AbortSignal) {
  if(id.startsWith("n-pin-")) return unpin(id,signal).then(()=>{});
  return request<void>(docUrl(id), { method: "DELETE", signal: signal ?? null });
}

export function fetchDelegatedReviews(plannerSessionId: string, signal?: AbortSignal) {
  return request<DelegatedReviewsResponse>(
    `/api/sessions/${encodeURIComponent(plannerSessionId)}/delegated-reviews`,
    { signal: signal ?? null },
  ).then((response) => {
    if (!response || typeof response.planner_session_id !== "string" || !Array.isArray(response.children))
      throw new Error("Controller returned invalid delegated reviews.");
    return {
      ...response,
      children: response.children.map((child) => ({
        ...child,
        docs: checkedList({ docs: child.docs }).docs,
      })),
    };
  });
}

export function fetchReviewRecognizers(sessionId: string, signal?: AbortSignal) {
  return request<AdvertisedRecognizersResponse>(`/api/review-recognizers?session_id=${encodeURIComponent(sessionId)}`, {
    signal: signal ?? null,
  });
}
