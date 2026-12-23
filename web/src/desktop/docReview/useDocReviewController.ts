import { useState } from "react";
import { useOptionalDesktopWorkspace } from "../DesktopWorkspaceController";
import type { DocReviewProps } from "./DesktopDocReview";
import type { DocumentBlock } from "./blockSegmenter";
import { desktopCompositionActive } from "../commands/keyIntent";
import {
  compileReviewText,
  reviewProvenanceText,
  type ReadingMode,
  type ReviewNote,
} from "./annotations";
import { useAnnotations } from "./useAnnotations";
import { useDocTranslation } from "./useDocTranslation";
import { useDocViewport } from "./useDocViewport";
import { useReviewedDocument, useSegmentedDocument } from "./useReviewedDocument";
import { blockTranslatedQuote } from "./translationModel";
import { reviewStatus } from "./reviewSnapshot";
import { useReviewTarget } from "./useReviewTarget";
import { useReviewApproval } from "./useReviewApproval";

export { useReviewTarget } from "./useReviewTarget";
export { docReviewCommands } from "./docReviewCommands";

interface CommentDraft {
  block: DocumentBlock;
  revision: string;
  mode: ReadingMode;
  translatedQuote?: string;
  text: string;
}
const EMPTY_BLOCKS: DocumentBlock[] = [];

function useReadingMode(initial: ReadingMode = "en", readingRequest?: number) {
  const [mode, setMode] = useState<ReadingMode>(initial);
  const request = JSON.stringify([initial, readingRequest]);
  const [requested, setRequested] = useState(request);
  if (request !== requested) {
    setRequested(request);
    setMode(initial);
  }
  const [preferred, setPreferred] = useState<ReadingMode>("bilingual");
  const choose = (next: ReadingMode) => {
    if (desktopCompositionActive()) return;
    setMode(next);
    if (next !== "en") setPreferred(next);
  };
  return {
    mode,
    choose,
    cycle: () => choose(mode === "en" ? "bilingual" : mode === "bilingual" ? "zh" : "en"),
    toggle: () => choose(mode === "en" ? preferred : "en"),
  };
}

function guardedAction(action?: () => void): (() => void) | undefined {
  return action
    ? () => {
        if (!desktopCompositionActive()) action();
      }
    : undefined;
}

function compiledNotes(props: DocReviewProps, revision: string, notes: readonly ReviewNote[]) {
  const provenance =
    props.docId || props.notesTargetSessionId
      ? { ...(props.docId ? { docId: props.docId } : {}), sessionId: props.sessionId ?? null }
      : undefined;
  const local = compileReviewText(props.docPath, revision, notes, provenance);
  return [
    local,
    // A retargeted batch still needs provenance when its only pending notes
    // are from other files, not the file currently on screen.
    !local && props.otherArtifactNotes && provenance ? reviewProvenanceText(provenance) : undefined,
    props.otherArtifactNotes,
  ]
    .filter(Boolean)
    .join("\n\n");
}

function nextHeading(blocks: readonly DocumentBlock[], current: number, direction: number) {
  const headings = blocks.filter((b) => b.kind === "heading");
  return direction > 0
    ? headings.find((b) => b.index > current)
    : headings.findLast((b) => b.index < current);
}

const hasFrontmatter = (kind: DocReviewProps["kind"]) =>
  ["workspace_file", "vasco_spec", "cowboy_draft", "draft_ref"].includes(kind);

/** Versions of one document share its name, so an edit reuses its translation. */
const translatedDocument = (props: DocReviewProps, text: string) => ({
  library: props.docId ? `doc:${props.docId}` : `session:${props.sessionId ?? "none"}`,
  path: props.docPath,
  text,
  frontmatter: hasFrontmatter(props.kind),
});

export function useDocReviewController(props: DocReviewProps) {
  const snapshot = useReviewedDocument(props);
  const reviewed = snapshot.reviewed;
  const frontmatter = hasFrontmatter(props.kind);
  const parsed = useSegmentedDocument(reviewed.text, frontmatter);
  const blocks = parsed?.document?.blocks ?? EMPTY_BLOCKS;
  const model = useAnnotations(props.sessionId ?? "unbound", props.docPath, blocks, props.docId);
  const target = useReviewTarget(props.sessionId, {
    ...(props.notesTargetSessionId ? { notesTargetSessionId: props.notesTargetSessionId } : {}),
    ...(reviewed.approvalTargetSessionId !== undefined
      ? { serverApprovalTargetId: reviewed.approvalTargetSessionId }
      : {}),
    ...(reviewed.approvalTargetReason !== undefined
      ? { serverApprovalReason: reviewed.approvalTargetReason }
      : {}),
    ...(reviewed.delegated !== undefined ? { delegated: reviewed.delegated } : {}),
    ...(props.targetWritable !== undefined ? { targetWritable: props.targetWritable } : {}),
    detached: snapshot.status === "detached",
  });
  const workspace = useOptionalDesktopWorkspace();
  const inScope =
    props.focused !== false && (!workspace || workspace.focusedRegion === "cockpit.doc");
  const reading = useReadingMode(props.initialReadingMode, props.readingRequest);
  const viewport = useDocViewport(blocks);
  const source = translatedDocument(props, reviewed.text);
  const translation = useDocTranslation(blocks, reading.mode, viewport, source);
  const [cursor, setCurrent] = useState(0);
  const [note, setNote] = useState(0);
  const [comment, setComment] = useState<CommentDraft | null>(null);
  const [diff, setDiff] = useState(false);
  const canAnnotate = snapshot.status === "live" && reviewStatus(reviewed) === "live";
  const current = Math.min(cursor, Math.max(0, blocks.length - 1));
  const compiled = compiledNotes(props, reviewed.revision, model.notes);
  const approval = useReviewApproval({
    props,
    reviewed,
    stale: snapshot.stale,
    target,
    mode: reading.mode,
    translationsVerified:
      Boolean(parsed?.document) && translation.allVerified && !translation.degradedReason,
    commenting: comment !== null,
  });
  const canStageNotes = Boolean(
    compiled && (target.target || props.onPickNotesTarget) && !comment && !approval.quickApproval,
  );
  const move = (index: number, scroll = true) => {
    const next = Math.max(0, Math.min(index, blocks.length - 1));
    setCurrent(next);
    if (scroll) viewport.rowRefs.current[next]?.scrollIntoView({ block: "nearest" });
  };
  const heading = (direction: number) => {
    const next = nextHeading(blocks, current, direction);
    if (next) move(next.index);
  };
  const selectNote = (index: number) => {
    const next = Math.max(0, Math.min(index, model.notes.length - 1));
    setNote(next);
    const anchor = model.notes[next]?.blockIndex;
    if (anchor !== undefined) move(anchor);
  };
  const startComment = () => {
    const block = blocks[current];
    if (!canAnnotate || !block || desktopCompositionActive()) return;
    const mode = translation.englishOnly ? "en" : reading.mode;
    const translatedQuote =
      mode !== "en" ? blockTranslatedQuote(block, translation.results) : undefined;
    setComment({
      block,
      revision: reviewed.revision,
      text: "",
      mode,
      ...(translatedQuote ? { translatedQuote } : {}),
    });
  };
  const save = () => {
    if (!canAnnotate || !comment || desktopCompositionActive()) return;
    if (comment.text.trim())
      model.add(
        comment.block,
        comment.revision,
        comment.text.trim(),
        comment.mode,
        comment.translatedQuote,
      );
    setComment(null);
  };
  const toggleDiff = () => {
    if (!snapshot.canDiff || desktopCompositionActive()) return;
    if (!diff) viewport.scrollRef.current?.scrollTo({ top: 0 });
    setDiff(!diff);
  };
  const reload = () => {
    if (!snapshot.canReload || desktopCompositionActive()) return;
    snapshot.reload();
    if (snapshot.status !== "live" || !snapshot.stale) return;
    setDiff(false);
    setCurrent(0);
    viewport.scrollRef.current?.scrollTo({ top: 0 });
  };
  return {
    ...snapshot,
    ...approval,
    parsed,
    blocks,
    model,
    target,
    inScope,
    reading,
    viewport,
    translation,
    current,
    note,
    selectNote,
    comment,
    setComment,
    diff: diff && snapshot.canDiff,
    toggleDiff,
    compiled,
    move,
    heading,
    startComment,
    save,
    canAnnotate,
    canStageNotes,
    stageNotes: () => {
      if (!canStageNotes) return;
      if (target.target) target.stage(compiled);
      else props.onPickNotesTarget?.(compiled);
    },
    reload,
    pin: guardedAction(
      ["live", "closed_in_git", "removed"].includes(snapshot.status) ? props.onPin : undefined,
    ),
    promote: guardedAction(props.onPromote),
    openSession: guardedAction(
      props.sessionId && snapshot.status !== "detached" && props.onOpenSession
        ? () => props.onOpenSession?.(reading.mode)
        : undefined,
    ),
    removeDoc: guardedAction(props.onRemove),
    restoreDoc: guardedAction(props.onRestore),
  };
}
