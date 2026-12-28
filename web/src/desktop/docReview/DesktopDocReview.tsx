import { Box, Stack } from "@mui/material";
import { useMemo, useRef } from "react";
import { Action, KeyScope, Notice, Text, UI_RADIUS, useUiTokens, uiSize } from "../../ui";
import { desktopCompositionActive } from "../commands/keyIntent";
import { unifiedDiff } from "../../tools/diff";
import { docReviewCommands, useDocReviewController } from "./useDocReviewController";
import { BilingualDocRows } from "./BilingualDocRows";
import { DocNotesRail } from "./DocNotesRail";
import { DocReviewFooter } from "./DocReviewFooter";
import { DocReviewHeader } from "./DocReviewHeader";
import { docMonoSx, docPageSx, docReaderSx } from "./docReviewStyles";
import { ReviewCommands } from "./useReviewCommands";
import {
  reviewDocumentKey,
  reviewTruncated,
  type DocReviewKind,
  type ReviewSnapshot,
} from "./reviewSnapshot";
import { translationDegradedMessage } from "./translationModel";
import { useApprovedDiff } from "./useReviewedDocument";
import { ConfirmApproveSheet } from "./ConfirmApproveSheet";

export interface DocReviewProps extends ReviewSnapshot {
  kind: DocReviewKind;
  docPath: string;
  previousText?: string;
  /** The host's successful explicit reload, distinct from a passive live poll. */
  refreshGeneration?: number;
  diskChanged?: boolean;
  refreshPending?: boolean;
  approvalBlockedReason?: string;
  approvalGuardNow?: () => string | undefined;
  originatingSessionStatus?: string | null;
  readingRequest?: number;
  initialReadingMode?: import("./annotations").ReadingMode;
  onPickNotesTarget?: (compiled: string) => void;
  otherArtifactNotes?: string;
  /** The immutable originating session (null after purge). */
  sessionId?: string | null;
  /** Changes only where review notes are staged, never an approval target. */
  notesTargetSessionId?: string;
  /** For isolated fixtures only; real readers consult the session inventory. */
  targetWritable?: boolean;
  /** Queue a separate message in sessionId, using the supplied operation ID.
   * Do not append to, replace, or send the existing composer draft. */
  onQuickApprove?: (prompt: string, operationId: string) => void | Promise<void>;
  focused?: boolean;
  onRefresh?: () => void;
  onOpenPath?: (path: string) => void;
  onPin?: () => void;
  /** Whether onPin would remove an existing pin. */
  pinned?: boolean;
  /** A host fact worth stating beside the revision, e.g. "In Trash". */
  contextLabel?: string;
  onPromote?: () => void;
  onOpenSession?: (mode: import("./annotations").ReadingMode) => void;
  onRemove?: () => void;
  onRestore?: () => void;
}

type Controller = ReturnType<typeof useDocReviewController>;

function DiffText({ from, to, label }: { from: string; to: string; label: string }) {
  const diff = useMemo(() => unifiedDiff(from, to), [from, to]);
  const tokens = useUiTokens();
  return (
    <Box
      sx={{
        mb: uiSize(16),
        overflow: "hidden",
        border: `1px solid ${tokens.border.default}`,
        borderRadius: `${UI_RADIUS.control}px`,
        bgcolor: tokens.surface.panel,
      }}
    >
      <Stack
        direction="row"
        alignItems="center"
        sx={{
          gap: uiSize(8),
          px: uiSize(12),
          py: uiSize(6),
          borderBottom: `1px solid ${tokens.border.subtle}`,
        }}
      >
        <Text role="caption" weight={620} sx={{ flex: 1 }}>
          {label}
        </Text>
        <Text role="mono" tone="success">{`+${diff.added}`}</Text>
        <Text role="mono" tone="error">{`−${diff.removed}`}</Text>
      </Stack>
      {diff.added || diff.removed ? (
        <Box component="pre" sx={{ ...docMonoSx, py: uiSize(6) }}>
          {diff.text.split("\n").map((line, i) => {
            const tone =
              line[0] === "+"
                ? tokens.diff.added
                : line[0] === "-"
                  ? tokens.diff.removed
                  : undefined;
            return (
              <Box
                component="div"
                key={i}
                sx={{
                  px: uiSize(12),
                  minHeight: "1.55em",
                  color: tone ? tokens.text.primary : tokens.text.secondary,
                  ...(tone ? { bgcolor: tone.bg } : {}),
                }}
              >
                {line}
              </Box>
            );
          })}
        </Box>
      ) : (
        <Text role="caption" as="div" tone="muted" sx={{ px: uiSize(12), py: uiSize(8) }}>
          Markdown text unchanged (metadata or revision may have changed).
        </Text>
      )}
    </Box>
  );
}

function DocDiff({ c, props }: { c: Controller; props: DocReviewProps }) {
  // Prefer the amended disk package for the approved baseline if the first
  // poll noticed an amendment; retain a separate reviewed-to-disk comparison.
  const live = c.status === "live";
  const latest = live && (props.spec?.derived_state === "Amended" || c.stale) ? props : c.reviewed;
  const approved = useApprovedDiff(props.sessionId ?? undefined, latest, c.diff && live);
  if (!c.diff) return null;
  return (
    <>
      {live && c.stale && (
        <DiffText from={c.reviewed.text} to={props.text} label="Reviewed snapshot → disk" />
      )}
      {live && approved.required ? (
        approved.result?.error ? (
          <Notice tone="warning">{approved.result.error}</Notice>
        ) : approved.result?.text !== undefined ? (
          <DiffText
            from={approved.result.text}
            to={latest.text}
            label="Approved blob → current snapshot"
          />
        ) : (
          <Text tone="muted">
            {approved.oid ? "Loading approved blob…" : "No approved blob available"}
          </Text>
        )
      ) : c.previousText !== undefined ? (
        <DiffText
          from={c.previousText}
          to={c.reviewed.text}
          label="Last viewed → reviewed snapshot"
        />
      ) : (
        (!live || !c.stale) && <Text tone="muted">No previous revision available</Text>
      )}
    </>
  );
}

function DocStatus({ c, props }: { c: Controller; props: DocReviewProps }) {
  switch (c.status) {
    case "live":
      return c.stale ? (
        <Notice
          compact
          tone="warning"
          action={
            <Stack direction="row" gap={0.5}>
              <Action shortcut="gR" onClick={c.reload}>
                Reload
              </Action>
              <Action disabled={!c.canDiff} shortcut="D" onClick={c.toggleDiff}>
                Diff
              </Action>
            </Stack>
          }
        >
          Updated — {props.spec || c.reviewed.spec ? "Spec" : "Document"} changed on disk
        </Notice>
      ) : null;
    case "unavailable":
      return (
        <Notice
          compact
          tone="warning"
          action={
            <Action disabled={!c.canReload} shortcut="gR" onClick={c.reload}>
              Retry
            </Action>
          }
        >
          Worktree temporarily unavailable — retaining last snapshot. {props.error}
        </Notice>
      );
    case "closed_in_git": {
      const sha = props.closedIn ?? c.reviewed.closedIn;
      const targets =
        props.livingSpecTargets ??
        props.spec?.spec_meta?.targets ??
        c.reviewed.livingSpecTargets ??
        c.reviewed.spec?.spec_meta?.targets ??
        [];
      return (
        <Stack gap={0.5}>
          <Notice compact tone="neutral">
            Closed · Archived{sha ? ` @ ${sha.slice(0, 12)}` : ""}
          </Notice>
          {targets.length > 0 && (
            <Stack direction="row" gap={0.5} alignItems="center" flexWrap="wrap" sx={{ px: 1 }}>
              <Text tone="muted">Living Specs</Text>
              {targets.map((path) => (
                <Action
                  key={path}
                  disabled={!props.onOpenPath}
                  onClick={() => {
                    if (!desktopCompositionActive()) props.onOpenPath?.(path);
                  }}
                >
                  {path}
                </Action>
              ))}
            </Stack>
          )}
        </Stack>
      );
    }
    case "removed":
      return (
        <Notice
          compact
          tone="warning"
          action={
            (c.removeDoc || c.pin) && <Action onClick={c.removeDoc ?? c.pin}>Unpin / Remove</Action>
          }
        >
          Removed from worktree (last snapshot)
        </Notice>
      );
    case "deleted_draft":
      return (
        <Notice
          compact
          tone="neutral"
          action={
            <Stack direction="row" gap={0.5}>
              {c.restoreDoc && <Action onClick={c.restoreDoc}>Restore</Action>}
              {c.removeDoc && <Action onClick={c.removeDoc}>Remove</Action>}
            </Stack>
          }
        >
          Draft deleted
        </Notice>
      );
    case "detached":
      return (
        <Notice
          compact
          tone="neutral"
          action={c.removeDoc && <Action onClick={c.removeDoc}>Remove</Action>}
        >
          Originating session deleted (read-only snapshot)
        </Notice>
      );
  }
}

/** Everything that qualifies the page below, inset from the pane edges so a
 * notice reads as a card rather than a second toolbar. */
function DocNotices({ c, props }: { c: Controller; props: DocReviewProps }) {
  return (
    <Stack
      sx={{
        flexShrink: 0,
        gap: uiSize(6),
        px: uiSize(12),
        pt: uiSize(8),
        "&:empty": { display: "none" },
      }}
    >
      <DocStatus c={c} props={props} />
      {(reviewTruncated(c.reviewed) || reviewTruncated(props)) && (
        <Notice compact tone="warning">
          Preview truncated — approval disabled
        </Notice>
      )}
      {c.translation.degradedReason && c.reading.mode !== "en" && (
        <Notice
          compact
          tone="neutral"
          action={
            <Action shortcut="R" onClick={() => c.translation.retry(c.current)}>
              Retry translation
            </Action>
          }
        >
          {c.translation.englishOnly ? "English only" : "Some text stays in English"} —{" "}
          {translationDegradedMessage(c.translation.degradedReason, c.translation.degradedMessage)}
        </Notice>
      )}
    </Stack>
  );
}

function ReviewDocument(props: DocReviewProps) {
  const c = useDocReviewController(props);
  const reader = useRef<HTMLDivElement>(null);
  return (
    <KeyScope focused={c.inScope}>
      <Stack
        ref={reader}
        data-ui-doc-review
        data-doc-reading-mode={c.reading.mode}
        data-doc-review-status={c.status}
        data-desktop-region="cockpit.doc"
        data-desktop-keys="own"
        data-desktop-focus-default
        tabIndex={0}
        sx={{ flex: 1, minHeight: 0, minWidth: 0, overflow: "hidden", outline: "none" }}
      >
        <ReviewCommands enabled={props.focused !== false} commands={docReviewCommands(c)} />
        <DocReviewHeader c={c} props={props} />
        <DocNotices c={c} props={props} />
        <Stack direction="row" sx={{ flex: 1, minHeight: 0, minWidth: 0 }}>
          <Box ref={c.viewport.scrollRef} data-cockpit-reader-scroll sx={docReaderSx}>
            <Box sx={docPageSx(c.reading.mode === "bilingual" && !c.translation.englishOnly)}>
              <DocDiff c={c} props={props} />
              <BilingualDocRows
                c={c}
                {...(props.onOpenPath ? { path: props.docPath, openPath: props.onOpenPath } : {})}
              />
            </Box>
          </Box>
          <DocNotesRail c={c} />
        </Stack>
        <DocReviewFooter c={c} focusReader={() => reader.current?.focus({ preventScroll: true })} />
        {c.quickApproval && (
          <ConfirmApproveSheet
            intent={c.quickApproval}
            session={c.target.approvalSession}
            sourceSession={c.target.sourceSession}
            onCancel={c.cancelQuickApproval}
            onConfirm={() => void c.confirmQuickApproval()}
          />
        )}
      </Stack>
    </KeyScope>
  );
}

export function DocReviewSurface(props: DocReviewProps) {
  return (
    <ReviewDocument
      key={reviewDocumentKey(props.docId, props.sessionId, props.docPath)}
      {...props}
    />
  );
}
export const DesktopDocReview = DocReviewSurface;
