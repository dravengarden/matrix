// Single Prompt, multiple sessions (L10 / architecture §2.1).
//
// This is local state, not authority to start a worker. The stage controller
// projects the targets that are writable from current authoritative session
// facts. It may observe any session, including a dormant one, without
// calling openSession. No ambient activeSessionId or sessions[0] fallback.
import type { Attachment } from "../../attachments";
import type { DeliveryMode } from "../../deliveryPolicy";
import {
  createStageStore,
  isRecord,
  type LocalStageStorage,
  stageStorage,
  type StageStore,
  validId,
} from "./deviceLocalStore";
import { PANE_SLOTS, type PaneSlotId, type StageSurface } from "./tilingStore";

export interface PromptTarget {
  readonly sessionId: string;
  readonly paneId: PaneSlotId;
}

export interface PromptCaret {
  readonly anchor: number;
  readonly head: number;
}

export interface PromptDraft {
  readonly sessionId: string;
  readonly draftRevision: number;
  readonly text: string;
  readonly attachments: readonly Attachment[];
  readonly caret: PromptCaret;
  readonly composing: boolean;
}

export interface PromptTargetState {
  readonly target: PromptTarget | null;
  readonly pinned: boolean;
  /** Every switch (including A → B → A) invalidates old editor callbacks. */
  readonly bindingRevision: number;
  readonly writableTargets: readonly PromptTarget[];
  readonly drafts: ReadonlyMap<string, PromptDraft>;
}

export function createPromptTargetState(): PromptTargetState {
  return {
    target: null,
    pinned: false,
    bindingRevision: 0,
    writableTargets: [],
    drafts: new Map(),
  };
}

/** Persist the target/pin only when a workspace identity is provided.
 * The real draft repository owns durable content; never make a second
 * localStorage copy of attachments or unsent text. Restored bindings have
 * no write authority until fresh writable-target facts are projected. */
export function createPromptTargetStore(
  workspaceId?: string,
  storage: LocalStageStorage | null = stageStorage(),
): StageStore<PromptTargetState> {
  const initial = createPromptTargetState();
  if (!workspaceId) return createStageStore(initial);
  return createStageStore(initial, {
    key: `matrix.desktop.prompt-target.v1:${encodeURIComponent(workspaceId)}`,
    legacyKey: `cowboy.desktop.prompt-target.v1:${encodeURIComponent(workspaceId)}`,
    storage,
    decode: (raw) => {
      if (!isRecord(raw) || !isRecord(raw.target) || !validId(raw.target.sessionId)) return initial;
      const paneId = PANE_SLOTS.find((id) => id === (raw.target as Record<string, unknown>).paneId);
      return paneId === undefined
        ? initial
        : {
            ...initial,
            target: { sessionId: raw.target.sessionId, paneId },
            pinned: raw.pinned === true,
          };
    },
    encode: ({ target, pinned }) => ({ target, pinned }),
  });
}

function sameTarget(a: PromptTarget | null, b: PromptTarget | null): boolean {
  return a === b || (!!a && !!b && a.sessionId === b.sessionId && a.paneId === b.paneId);
}

function cloneDraft(draft: PromptDraft): PromptDraft {
  return {
    ...draft,
    attachments: draft.attachments.map((attachment) => structuredClone(attachment)),
    caret: { ...draft.caret },
  };
}

export function promptDraft(state: PromptTargetState, sessionId: string): PromptDraft {
  return (
    state.drafts.get(sessionId) ?? {
      sessionId,
      draftRevision: 0,
      text: "",
      attachments: [],
      caret: { anchor: 0, head: 0 },
      composing: false,
    }
  );
}

/** A surface can be observed without selecting or waking its worker. Only
 * a writable session surface participates in follow-last-writable. */
export function writablePromptTarget(
  paneId: PaneSlotId,
  surface: StageSurface | null,
  isWritable: (sessionId: string) => boolean,
): PromptTarget | null {
  return surface?.kind === "session" && validId(surface.sessionId) && isWritable(surface.sessionId)
    ? { paneId, sessionId: surface.sessionId }
    : null;
}

/** Reproject authority. A disappeared or read-only pinned target stays
 * visibly bound but cannot send. Do not silently substitute another pane. */
export function setWritableTargets(
  state: PromptTargetState,
  targets: readonly PromptTarget[],
): PromptTargetState {
  const writableTargets = targets
    .filter((target) => validId(target.sessionId))
    .map((target) => ({ ...target }));
  // Swapping/compacting pane slots may move the pinned session to another
  // slot. Retain its identity only if that destination is unambiguous.
  const matching = state.target
    ? writableTargets.filter((target) => target.sessionId === state.target?.sessionId)
    : [];
  const moved =
    state.target &&
    !writableTargets.some((target) => sameTarget(target, state.target)) &&
    matching.length === 1
      ? matching[0]
      : null;
  return {
    ...state,
    writableTargets,
    ...(moved ? { target: moved, bindingRevision: state.bindingRevision + 1 } : {}),
  };
}

export function boundPromptTarget(state: PromptTargetState): PromptTarget | null {
  return state.writableTargets.find((target) => sameTarget(target, state.target)) ?? null;
}

export interface EditorBinding {
  readonly sessionId: string;
  readonly bindingRevision: number;
}

export function promptEditorBinding(state: PromptTargetState): EditorBinding | null {
  return state.target
    ? { sessionId: state.target.sessionId, bindingRevision: state.bindingRevision }
    : null;
}

function ownsBinding(state: PromptTargetState, binding: EditorBinding): boolean {
  return (
    state.target?.sessionId === binding.sessionId &&
    state.bindingRevision === binding.bindingRevision
  );
}

// ACP blocks are JSON values. Compare their leaves directly rather than
// serializing large inline payloads; keep the saved copy mutation-isolated.
function sameJsonValue(left: unknown, right: unknown): boolean {
  if (left === right) return true;
  if (!left || !right || typeof left !== "object" || typeof right !== "object")
    return false;
  const a = left as Record<string, unknown>;
  const b = right as Record<string, unknown>;
  const keys = Object.keys(a);
  return keys.length === Object.keys(b).length && keys.every(
    (key) => Object.hasOwn(b, key) && sameJsonValue(a[key], b[key]),
  );
}

export function sameAttachmentList(
  current: readonly Attachment[],
  next: readonly Attachment[],
): boolean {
  return current.length === next.length &&
    current.every((attachment, index) => sameJsonValue(attachment, next[index]));
}

/** Guard 1: a delayed editor callback from another binding cannot overwrite
 * the current buffer. Save text, attachments, IME and caret in ONE update.
 * Every content edit gets a new revision, even if content later reverts. */
export function writePromptDraft(
  state: PromptTargetState,
  binding: EditorBinding,
  expectedDraftRevision: number,
  draft: Omit<PromptDraft, "sessionId" | "draftRevision">,
): PromptTargetState {
  if (!ownsBinding(state, binding)) return state;
  const current = promptDraft(state, binding.sessionId);
  if (current.draftRevision !== expectedDraftRevision) return state;
  const sameAttachments = sameAttachmentList(current.attachments, draft.attachments);
  const drafts = new Map(state.drafts);
  drafts.set(
    binding.sessionId,
    {
      ...draft,
      attachments: sameAttachments
        ? current.attachments
        : draft.attachments.map((attachment, index) => {
            const saved = current.attachments[index];
            return saved && sameJsonValue(saved, attachment) ? saved : structuredClone(attachment);
          }),
      caret: { ...draft.caret },
      sessionId: binding.sessionId,
      draftRevision: current.draftRevision + (current.text === draft.text && sameAttachments ? 0 : 1),
    },
  );
  return { ...state, drafts };
}

export interface PromptTargetSwap {
  readonly state: PromptTargetState;
  readonly draft: PromptDraft | null;
  readonly status: "swapped" | "unchanged" | "pinned" | "composing" | "unavailable" | "stale";
}

interface OutgoingEditorSnapshot {
  readonly binding: EditorBinding;
  readonly draft: PromptDraft;
}

/** Follow writable pane focus unless pinned; an explicit menu pick can
 * retarget even while pinned. The outgoing editor snapshot, when supplied,
 * must belong to the current binding/revision. Composition must settle in
 * the old editor first; the caller can retry after compositionend. */
export function swapPromptTarget(
  state: PromptTargetState,
  next: PromptTarget | null,
  { explicit = false, outgoing }: { explicit?: boolean; outgoing?: OutgoingEditorSnapshot } = {},
): PromptTargetSwap {
  const current = state.target ? promptDraft(state, state.target.sessionId) : null;
  const unchanged = (status: PromptTargetSwap["status"]): PromptTargetSwap => ({
    state,
    draft: current,
    status,
  });
  if (!next) return unchanged("unchanged"); // read-only surface focus
  if (state.pinned && !explicit) return unchanged("pinned");
  if (!state.writableTargets.some((target) => sameTarget(target, next)))
    return unchanged("unavailable");
  if (sameTarget(state.target, next)) return unchanged("unchanged");
  if (
    outgoing &&
    (!ownsBinding(state, outgoing.binding) ||
      outgoing.draft.sessionId !== outgoing.binding.sessionId ||
      outgoing.draft.draftRevision !== current?.draftRevision)
  )
    return unchanged("stale");
  if (current?.composing || outgoing?.draft.composing) return unchanged("composing");
  // Snapshot the old editor before exposing the new editor binding; the
  // entire swap is visible to subscribers in one commit, never in-between.
  const saved = outgoing
    ? writePromptDraft(state, outgoing.binding, outgoing.draft.draftRevision, outgoing.draft)
    : state;
  const switched = { ...saved, target: { ...next }, bindingRevision: state.bindingRevision + 1 };
  return { state: switched, draft: promptDraft(switched, next.sessionId), status: "swapped" };
}

export function togglePromptPin(state: PromptTargetState): PromptTargetState {
  if (!state.pinned && !boundPromptTarget(state)) return state;
  return { ...state, pinned: !state.pinned };
}

/** Guard 2: the send intent is captured synchronously, before *any* await
 * (including attachment preparation, delivery-options or cmid persistence).
 * All later work uses this envelope, NEVER the newly focused session. */
export type PromptDeliveryMode = DeliveryMode | "send" | "front" | "send_and_pause";
export interface PromptSendCapture {
  readonly sessionId: string;
  readonly draftRevision: number;
  readonly deliveryMode: PromptDeliveryMode;
  readonly cmid: string;
  readonly text: string;
  readonly attachments: readonly Attachment[];
}

export function capturePromptSend(
  state: PromptTargetState,
  binding: EditorBinding,
  expectedDraftRevision: number,
  deliveryMode: PromptDeliveryMode,
  cmid: string,
): PromptSendCapture | null {
  if (!ownsBinding(state, binding) || !boundPromptTarget(state) || !validId(cmid)) return null;
  const draft = promptDraft(state, binding.sessionId);
  if (
    draft.draftRevision !== expectedDraftRevision ||
    draft.composing ||
    draft.attachments.some((attachment) => attachment.pending) ||
    (!draft.text.trim() && draft.attachments.length === 0)
  )
    return null;
  return {
    sessionId: binding.sessionId,
    draftRevision: draft.draftRevision,
    deliveryMode,
    cmid,
    text: draft.text,
    attachments: cloneDraft(draft).attachments,
  };
}

/** Call only once the captured prompt is durably accepted by the existing
 * delivery pipeline. Never clear later edits or the newly focused buffer.
 * A retry of the same accepted cmid therefore cannot erase new text. */
export function finishCapturedSend(
  state: PromptTargetState,
  capture: PromptSendCapture,
): PromptTargetState {
  const current = state.drafts.get(capture.sessionId);
  if (!current || current.draftRevision !== capture.draftRevision || current.composing)
    return state;
  const drafts = new Map(state.drafts);
  drafts.set(capture.sessionId, {
    sessionId: capture.sessionId,
    draftRevision: current.draftRevision + 1,
    text: "",
    attachments: [],
    caret: { anchor: 0, head: 0 },
    composing: false,
  });
  return { ...state, drafts };
}

export type PromptSiblingAction =
  | "queue"
  | "schedule"
  | "stop"
  | "clear"
  | "compact"
  | "approval"
  | "runConfig"
  | "fork";

export type SiblingActionSource =
  | { readonly kind: "prompt"; readonly binding: EditorBinding }
  | { readonly kind: "session"; readonly sessionId: string }
  | { readonly kind: "approval"; readonly sessionId: string; readonly requestKey: string };

/** Guard 3: queue/schedule/stop/etc bind explicitly at the source. An
 * approval always requires its originating request/session, not Prompt.
 * Guard 4: this resolves identity only; does not open/wake a session.
 * The caller supplies current action-specific authority (e.g. an approval
 * may belong to a session not currently visible in the stage). */
export function resolveSiblingActionTarget(
  state: PromptTargetState,
  action: PromptSiblingAction,
  source: SiblingActionSource,
  isAllowed: (sessionId: string, action: PromptSiblingAction, requestKey?: string) => boolean,
): string | null {
  if (action === "approval") {
    return source.kind === "approval" &&
      validId(source.sessionId) &&
      validId(source.requestKey) &&
      isAllowed(source.sessionId, action, source.requestKey)
      ? source.sessionId
      : null;
  }
  if (source.kind === "approval") return null;
  if (source.kind === "prompt") {
    const target = boundPromptTarget(state);
    return target && ownsBinding(state, source.binding) && isAllowed(target.sessionId, action)
      ? target.sessionId
      : null;
  }
  return validId(source.sessionId) && isAllowed(source.sessionId, action) ? source.sessionId : null;
}
