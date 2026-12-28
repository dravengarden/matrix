import { formatSessionBaseReference } from "../../review/reviewCompareModel";
import { FolderOpenOutlined } from "@mui/icons-material";
import { Box, Button, Stack, Typography } from "@mui/material";
import type { PullSummary } from "../../extensions/api";
import type { SessionMeta } from "../../protocol";
import type { CodeLanguage, GitCommitSummary } from "../../review/codeApi";
import type { GitReviewEntry } from "../../review/gitReviewModel";
import type { ReviewBufferMode } from "../../review/ownedReviewBuffer";
import type { Choice } from "../../review/remoteReviewSources";
import type { ReviewQuestion } from "../../review/reviewLineSelection";
import { reviewStateKey } from "../../reviewDirectoryDefault";
import type { CodeRevealRange } from "./CodeViewer";
import {
  DocumentView,
  type ReviewTarget,
  type SymbolPoint,
  type SymbolRestoreRequest,
} from "./DocumentView";
import { ReviewChanges } from "./ReviewChanges";
import { ReviewCommit } from "./ReviewCommit";
import { ReviewDocumentSlotsContext, type useReviewSlotContainers } from "./reviewDocumentSlots";
import { ReviewFileTree } from "./ReviewFileTree";
import { isMarkdownReviewPath } from "./reviewMarkdown";
import type { ReviewMode } from "./reviewMode";
import { ReviewRepository } from "./ReviewRepository";

export interface ReviewDrawerContentProps {
  mode: ReviewMode;
  workspaceIdentity: string | undefined;
  workspace: { sessionId: string; cwd?: string } | null | undefined;
  sourceTargetPath: string | undefined;
  dataRevision: number;
  contextLabel: string;
  navigationInline: boolean;
  inlineActionsContainer: HTMLElement | null;
  reviewedMarks: ReadonlySet<string>;
  gitComparison: string | null | undefined;
  preferredGitComparison: string | null | undefined;
  machineLabel: string | undefined;
  reviewRootPath: string | undefined;
  sessions: readonly SessionMeta[];
  currentMachineId: string | undefined;
  onOpenFile: (path: string) => void;
  onOpenDiff: (entry: GitReviewEntry, queue: GitReviewEntry[]) => void;
  onOpenCommit: (commit: GitCommitSummary) => void;
  onCloseDrawer: () => void;
  onRevision: (revision: string) => void;
  onComparisonChange: (comparison: string | null) => void;
  onComparisonResolved: (comparison: string | null) => void;
  onChanges: (entries: GitReviewEntry[]) => void;
  onOpenSession: (session: SessionMeta) => void;
  onOpenWorktree: ((path: string) => void) | undefined;
  linkedSession: { title: string; onOpen: () => void } | undefined;
  onOpenPull: ((choice: Choice, pull: PullSummary) => void) | undefined;
}

export function ReviewDrawerContent(props: ReviewDrawerContentProps): React.JSX.Element {
  const {
    mode,
    workspaceIdentity,
    workspace,
    sourceTargetPath,
    dataRevision,
    contextLabel,
    navigationInline,
    inlineActionsContainer,
    reviewedMarks,
    gitComparison,
    preferredGitComparison,
    machineLabel,
    reviewRootPath,
    sessions,
    currentMachineId,
    onOpenFile,
    onOpenDiff,
    onOpenCommit,
    onCloseDrawer,
    onRevision,
    onComparisonChange,
    onComparisonResolved,
    onChanges,
    onOpenSession,
    onOpenWorktree,
    linkedSession,
    onOpenPull,
  } = props;

  if (mode === "files") {
    return (
      <ReviewFileTree
        key={workspaceIdentity ?? "none"}
        sessionId={workspace?.sessionId}
        cwd={workspace?.cwd}
        onOpenFile={onOpenFile}
        currentPath={sourceTargetPath}
        onClose={onCloseDrawer}
        refreshToken={dataRevision}
        contextLabel={contextLabel}
        embedded={navigationInline}
        actionsContainer={inlineActionsContainer}
        documentChanges={
          <ReviewChanges
            sessionId={workspace?.sessionId}
            documentsOnly
            compact
            onPreview={onOpenFile}
            onOpenDiff={onOpenDiff}
            reviewed={reviewedMarks}
            onRevision={onRevision}
            comparison={gitComparison}
            preferredComparison={preferredGitComparison}
            onComparisonChange={onComparisonChange}
            onComparisonResolved={onComparisonResolved}
            refreshToken={dataRevision}
          />
        }
      />
    );
  }
  return (
    <ReviewRepository
      key={workspaceIdentity ?? "none"}
      sessionId={workspace?.sessionId}
      {...(machineLabel !== undefined ? { machineLabel } : {})}
      {...(reviewRootPath ? { projectPath: reviewRootPath } : {})}
      onOpenDiff={onOpenDiff}
      onOpenCommit={onOpenCommit}
      reviewed={reviewedMarks}
      onRevision={onRevision}
      comparison={gitComparison}
      preferredComparison={preferredGitComparison}
      onComparisonChange={onComparisonChange}
      onComparisonResolved={onComparisonResolved}
      onChanges={onChanges}
      onClose={onCloseDrawer}
      refreshToken={dataRevision}
      sessions={sessions}
      machineId={currentMachineId}
      onOpenSession={onOpenSession}
      embedded={navigationInline}
      actionsContainer={inlineActionsContainer}
      onOpenWorktree={onOpenWorktree}
      linkedSession={linkedSession}
      {...(onOpenPull ? { onOpenPull } : {})}
    />
  );
}

export interface ReviewDocumentPaneProps {
  mode: ReviewMode;
  target: ReviewTarget;
  commitTarget: { commit: GitCommitSummary; path?: string } | undefined;
  workspace: { sessionId: string; cwd?: string } | null | undefined;
  boundSessionId: string | undefined;
  resolvedDirectoryError: string | undefined;
  onOpenContextSwitcher: () => void;
  onSelectCommitPath: (path: string | undefined) => void;
  onCommitFiles: (paths: readonly string[]) => void;
  setInlineNavigationContainer: (node: HTMLElement | null) => void;
  documentSlots: ReturnType<typeof useReviewSlotContainers>[0];
  sendSelectionToAgent: ((text: string) => void) | undefined;
  explainSelection:
    | ((path: string, message: string, kind: ReviewQuestion) => Promise<void>)
    | undefined;
  bufferMode: ReviewBufferMode | undefined;
  dataRevision: number;
  active: boolean;
  outlineOpen: boolean;
  onOutlineClose: () => void;
  outlineLine: number | undefined;
  onOutlineSelect: (line: number) => void;
  onRevision: (revision: string | undefined) => void;
  markdownPreview: boolean;
  languageData: CodeLanguage | undefined;
  symbolRestore: SymbolRestoreRequest | undefined;
  closeSymbolRequest: number;
  onRestoreSymbolConsumed: (id: number) => void;
  onSymbolOpenChange: (point: SymbolPoint | undefined) => void;
  onVisibleSourceLine: (line: number) => void;
  onBufferUnavailable: () => void;
  readScrollPosition: (key: string) => unknown;
  rememberScrollPosition: (key: string, value: number) => void;
  onMarkdownLink: (href: string) => boolean;
  previewAnchor: { path: string; hash: string; id: number } | undefined;
  onNavigateCode: (
    location: { path: string; start: CodeRevealRange["start"]; end: CodeRevealRange["end"] },
    origin: SymbolPoint,
  ) => void;
}

export function ReviewDocumentPane(props: ReviewDocumentPaneProps): React.JSX.Element {
  const { mode, target, commitTarget, workspace, boundSessionId } = props;

  return (
    <>
      {(target.kind !== "changes" || commitTarget) && (
        <Box
          data-review-document-title
          sx={{
            pl: "max(env(safe-area-inset-left, 0px), 12px)",
            pr: "max(env(safe-area-inset-right, 0px), 12px)",
            py: 0.75,
            flexShrink: 0,
            borderBottom: 1,
            borderColor: "divider",
            "@media (max-height: 500px) and (min-width: 600px)": {
              display: "flex",
              alignItems: "center",
              gap: 2,
              "& > :first-child": { flex: 1 },
              "& > *": { minWidth: 0 },
            },
          }}
        >
          <Typography
            variant="caption"
            noWrap
            sx={{ display: "block", fontFamily: "var(--matrix-font-mono)" }}
          >
            {commitTarget
              ? (commitTarget.path ?? commitTarget.commit.subject)
              : target.kind !== "changes"
                ? target.path
                : ""}
          </Typography>
          {(target.kind === "diff" || commitTarget) && (
            <Typography variant="caption" color="text.secondary" noWrap sx={{ display: "block" }}>
              {commitTarget
                ? `Commit · ${commitTarget.commit.oid.slice(0, 8)}`
                : target.kind === "diff" &&
                  (target.comparison
                    ? `Compared with ${formatSessionBaseReference(target.comparison).replace(/^refs\/(heads|remotes)\//, "")}`
                    : target.scope === "staged"
                      ? "Staged"
                      : target.scope === "unstaged"
                        ? "Unstaged"
                        : "Conflict")}
            </Typography>
          )}
        </Box>
      )}
      {!workspace ? (
        <Stack
          component="main"
          alignItems="center"
          justifyContent="center"
          spacing={1.5}
          sx={{ flex: 1, px: 4, textAlign: "center" }}
        >
          <FolderOpenOutlined color="disabled" />
          <Typography color="text.secondary">
            {props.resolvedDirectoryError ?? "Choose a project or session to review"}
          </Typography>
          <Button onClick={props.onOpenContextSwitcher}>Choose project</Button>
        </Stack>
      ) : mode === "git" && commitTarget ? (
        <ReviewCommit
          sessionId={workspace.sessionId}
          commit={commitTarget.commit}
          selectedPath={commitTarget.path}
          onSelectPath={props.onSelectCommitPath}
          onFiles={props.onCommitFiles}
          readScrollPosition={props.readScrollPosition}
          rememberScrollPosition={props.rememberScrollPosition}
        />
      ) : target.kind === "changes" ? (
        <Box
          ref={props.setInlineNavigationContainer}
          component="main"
          aria-label={mode === "git" ? "Repository overview" : "Workspace files"}
          sx={{ flex: 1, minHeight: 0, overflow: "hidden" }}
        />
      ) : (
        <ReviewDocumentSlotsContext.Provider value={props.documentSlots}>
          <DocumentView
            key={`${reviewStateKey(boundSessionId, workspace.sessionId)}:${target.kind}:${target.path}:${
              target.kind === "diff" ? (target.comparison ?? target.scope) : "source"
            }`}
            sessionId={workspace.sessionId}
            reviewStateId={reviewStateKey(boundSessionId, workspace.sessionId)}
            onSendSelection={props.sendSelectionToAgent}
            onExplainSelection={props.explainSelection}
            bufferMode={props.bufferMode}
            dataRevision={props.dataRevision}
            active={props.active}
            outlineOpen={props.outlineOpen}
            onOutlineClose={props.onOutlineClose}
            outlineLine={props.outlineLine}
            onOutlineSelect={props.onOutlineSelect}
            target={target}
            onRevision={props.onRevision}
            markdownPreview={
              target.kind === "source" && isMarkdownReviewPath(target.path) && props.markdownPreview
            }
            languageData={props.languageData}
            restoreSymbol={props.symbolRestore}
            closeSymbolRequest={props.closeSymbolRequest}
            onRestoreSymbolConsumed={props.onRestoreSymbolConsumed}
            onSymbolOpenChange={props.onSymbolOpenChange}
            onVisibleSourceLine={props.onVisibleSourceLine}
            onBufferUnavailable={props.onBufferUnavailable}
            readScrollPosition={props.readScrollPosition}
            rememberScrollPosition={props.rememberScrollPosition}
            onMarkdownLink={props.onMarkdownLink}
            previewAnchor={props.previewAnchor}
            onNavigate={props.onNavigateCode}
          />
        </ReviewDocumentSlotsContext.Provider>
      )}
    </>
  );
}
