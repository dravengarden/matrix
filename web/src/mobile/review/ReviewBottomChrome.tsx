import {
  AccountTreeOutlined,
  ArrowBack,
  ArrowForward,
  ChatBubbleOutline,
  CheckCircle,
  CheckCircleOutline,
  Close,
  CloudOutlined,
  DifferenceOutlined,
  ExtensionOutlined,
  FormatListBulleted,
  Undo,
  VisibilityOutlined,
  WrapText,
} from "@mui/icons-material";
import { Badge, Box, Button, IconButton, Popover, Stack, Toolbar, Typography } from "@mui/material";
import { WorkspaceExtensionsButton } from "../../extensions/WorkspaceExtensionsButton";
import { navigationHaptic } from "../../haptic";
import { HintTooltip } from "../../HintTooltip";
import type { SessionMeta } from "../../protocol";
import { updateReviewSettings, type useReviewSettings } from "../../review/reviewSettings";
import { openMobileProduct } from "../appPagerMotion";
import { BOTTOM_NAV_PADDING } from "../bottomNavigation";
import type { ReviewTarget } from "./DocumentView";
import { ReviewContextButton } from "./ReviewContextButton";
import { sessionStatusColor } from "./ReviewContextSheet";
import { ReviewDiffPager, type useReviewSlotContainers } from "./reviewDocumentSlots";
import { isMarkdownReviewPath } from "./reviewMarkdown";
import type { ReviewMode } from "./reviewMode";
import { serviceMark } from "../../service/serviceFunctions";
import { ReviewModeSwitcher } from "./ReviewModeSwitcher";
import { ReviewMoreActions } from "./ReviewMoreActions";
import { ReviewTabStrip } from "./ReviewTabStrip";
import type { ReviewTab } from "./reviewTabs";

export type ReviewTabCloseRequest =
  | { kind: "one"; key: string; anchor: HTMLElement }
  | { kind: "others"; key: string; anchor: HTMLElement }
  | { kind: "all"; anchor: HTMLElement };

export interface ReviewBottomChromeProps {
  navigationInline: boolean;
  stripTabs: ReviewTab[];
  activeTabKey: string | undefined;
  onActivateTab: (tab: ReviewTab) => void;
  onBeforeTouchActivate: () => void;
  onRequestCloseTab: (key: string, anchor: HTMLElement) => void;
  onRequestCloseOthers: (key: string, anchor: HTMLElement) => void;
  onRequestCloseAll: (anchor: HTMLElement) => void;
  onTogglePinTab: (key: string) => void;
  onReorderTabs: (movingKey: string, targetKey: string) => void;
  mode: ReviewMode;
  target: ReviewTarget;
  navigationHistoryCount: number;
  navigationForwardCount: number;
  onNavigateBack: () => void;
  onNavigateForward: () => void;
  targetIsReviewed: boolean;
  currentRevision: string | undefined;
  onToggleReviewed: () => void;
  settings: ReturnType<typeof useReviewSettings>;
  markdownPreview: boolean;
  onToggleMarkdownPreview: () => void;
  reviewIndex: number;
  onMoveReview: (offset: number) => void;
  slotRefs: ReturnType<typeof useReviewSlotContainers>[1];
  outlineOpen: boolean;
  onOpenOutline: () => void;
  drawerOpen: boolean;
  displayedChangeCount: number;
  onToggleDrawer: () => void;
  repositoryBranch: string | undefined;
  changeCount: number;
  projectCodeContext: { project: string } | undefined;
  contextLabel: string;
  currentSession: SessionMeta | undefined;
  currentProject: string | undefined;
  hasWorkspace: boolean;
  workspaceSessionId: string | undefined;
  currentMachineId: string | undefined;
  onOpenContextSwitcher: () => void;
  onActivateReviewMode: (nextMode: ReviewMode) => void;
  contextReturnSession: SessionMeta | undefined;
  onReturnToSessionContext: () => void;
  canSelectRemoteReview: boolean;
  remoteReviewNumber: string | number | undefined;
  onSelectRemoteReview: () => void;
  tabCloseRequest: ReviewTabCloseRequest | undefined;
  tabCloseTitle: string;
  tabCloseDetail: string;
  tabCloseAction: string;
  onDismissTabClose: () => void;
  onConfirmTabClose: () => void;
}

function ReviewWrapAndPreviewButtons({
  target,
  settings,
  markdownPreview,
  onToggleMarkdownPreview,
}: Pick<
  ReviewBottomChromeProps,
  "target" | "settings" | "markdownPreview" | "onToggleMarkdownPreview"
>): React.JSX.Element {
  return (
    <>
      {target.kind === "source" && isMarkdownReviewPath(target.path) && markdownPreview ? (
        <IconButton
          aria-label={
            settings.markdownSoftWrap
              ? "Scroll Markdown code and tables sideways"
              : "Wrap Markdown code and tables"
          }
          aria-pressed={settings.markdownSoftWrap}
          color={settings.markdownSoftWrap ? "primary" : "default"}
          onClick={() =>
            updateReviewSettings({
              markdownSoftWrap: !settings.markdownSoftWrap,
            })
          }
        >
          <WrapText />
        </IconButton>
      ) : (
        target.kind !== "changes" && (
          <IconButton
            aria-label={settings.softWrap ? "Disable line wrapping" : "Enable line wrapping"}
            color={settings.softWrap ? "primary" : "default"}
            onClick={() => updateReviewSettings({ softWrap: !settings.softWrap })}
          >
            <WrapText />
          </IconButton>
        )
      )}
      {target.kind === "source" && isMarkdownReviewPath(target.path) && (
        <IconButton
          aria-label={markdownPreview ? "Show Markdown source" : "Preview Markdown"}
          aria-pressed={markdownPreview}
          color={markdownPreview ? "primary" : "default"}
          onClick={onToggleMarkdownPreview}
        >
          <VisibilityOutlined />
        </IconButton>
      )}
    </>
  );
}

function ReviewFileControlsToolbar(props: ReviewBottomChromeProps): React.JSX.Element {
  const {
    mode,
    target,
    navigationHistoryCount,
    navigationForwardCount,
    onNavigateBack,
    onNavigateForward,
    targetIsReviewed,
    currentRevision,
    onToggleReviewed,
    settings,
    markdownPreview,
    onToggleMarkdownPreview,
    reviewIndex,
    onMoveReview,
    slotRefs,
    outlineOpen,
    onOpenOutline,
    drawerOpen,
    displayedChangeCount,
    onToggleDrawer,
  } = props;

  return (
    <Toolbar
      data-review-file-controls
      variant="dense"
      sx={{
        minHeight: 44,
        px: 1,
        gap: 0.25,
        flexWrap: "wrap",
        "& .MuiIconButton-root": { width: 44, height: 44 },
        "@media (min-width: 600px)": { minHeight: 44 },
      }}
    >
      {mode === "files" && (navigationHistoryCount > 0 || navigationForwardCount > 0) && (
        <Stack direction="row" role="group" aria-label="Code navigation history">
          <IconButton
            aria-label="Back to previous code location"
            disabled={navigationHistoryCount === 0}
            onClick={onNavigateBack}
          >
            <ArrowBack />
          </IconButton>
          <IconButton
            aria-label="Forward to next code location"
            disabled={navigationForwardCount === 0}
            onClick={onNavigateForward}
          >
            <ArrowForward />
          </IconButton>
        </Stack>
      )}
      {target.kind === "diff" && (
        <IconButton
          aria-label={targetIsReviewed ? "Mark unreviewed" : "Mark reviewed"}
          color={targetIsReviewed ? "success" : "default"}
          disabled={!currentRevision}
          onClick={onToggleReviewed}
        >
          {targetIsReviewed ? <CheckCircle /> : <CheckCircleOutline />}
        </IconButton>
      )}
      <ReviewWrapAndPreviewButtons
        target={target}
        settings={settings}
        markdownPreview={markdownPreview}
        onToggleMarkdownPreview={onToggleMarkdownPreview}
      />
      {target.kind === "diff" && (
        <ReviewDiffPager
          index={reviewIndex}
          total={target.queue.length}
          onMove={onMoveReview}
          countsRef={slotRefs.counts}
          hunksRef={slotRefs.hunks}
        />
      )}
      <Box sx={{ flex: 1 }} />
      {target.kind === "source" && (
        <IconButton
          aria-label="Open file outline"
          aria-pressed={outlineOpen}
          color={outlineOpen ? "primary" : "default"}
          onClick={onOpenOutline}
        >
          <FormatListBulleted />
        </IconButton>
      )}
      <IconButton
        data-mobile-review-sidebar="true"
        aria-label={
          drawerOpen
            ? `Close ${mode === "git" ? "Git changes" : "file tree"} sidebar`
            : `Open ${mode === "git" ? "Git changes" : "file tree"} sidebar`
        }
        aria-pressed={drawerOpen}
        sx={{
          color: "text.primary",
          bgcolor: drawerOpen ? "action.selected" : "transparent",
        }}
        onClick={onToggleDrawer}
      >
        {mode === "git" ? (
          <Badge
            variant="dot"
            color="primary"
            invisible={displayedChangeCount === 0}
            slotProps={{
              badge: {
                "aria-label": `${displayedChangeCount} changed files`,
              },
            }}
            sx={{
              "& .MuiBadge-badge": {
                top: 3,
                right: 2,
                minWidth: 7,
                width: 7,
                height: 7,
              },
            }}
          >
            <DifferenceOutlined />
          </Badge>
        ) : (
          <AccountTreeOutlined />
        )}
      </IconButton>
    </Toolbar>
  );
}

function ReviewWorkbenchExtensionsMenu(props: ReviewBottomChromeProps): React.JSX.Element {
  const {
    navigationInline,
    target,
    slotRefs,
    workspaceSessionId,
    currentMachineId,
    contextReturnSession,
    onReturnToSessionContext,
    canSelectRemoteReview,
    remoteReviewNumber,
    onSelectRemoteReview,
  } = props;
  return (
    <WorkspaceExtensionsButton
      context={workspaceSessionId}
      machineId={currentMachineId}
      renderTrigger={({ disabled, open }) => (
        <ReviewMoreActions>
          {(close) => (
            <>
              {navigationInline && (
                <Box
                  ref={slotRefs.inlineActions}
                  sx={{ display: "flex", alignItems: "center", flexWrap: "wrap", minWidth: 0 }}
                />
              )}
              {target.kind === "diff" && (
                <Box
                  ref={slotRefs.actions}
                  data-review-document-actions
                  sx={{ "&:empty": { display: "none" } }}
                />
              )}
              {contextReturnSession && (
                <Button
                  aria-label={`Back to session ${contextReturnSession.title}`}
                  onClick={() => {
                    close();
                    onReturnToSessionContext();
                  }}
                  startIcon={<Undo />}
                  sx={{ minHeight: 44, textTransform: "none" }}
                >
                  Back to {contextReturnSession.title}
                </Button>
              )}
              {canSelectRemoteReview && (
                <Button
                  aria-label={
                    remoteReviewNumber !== undefined
                      ? `Review remote PR #${remoteReviewNumber}`
                      : "Associate remote PR"
                  }
                  startIcon={<CloudOutlined />}
                  sx={{ minHeight: 44, textTransform: "none" }}
                  onClick={() => {
                    close();
                    onSelectRemoteReview();
                  }}
                >
                  {remoteReviewNumber !== undefined ? `PR #${remoteReviewNumber}` : "Remote PR"}
                </Button>
              )}
              <Button
                aria-label="Open extensions"
                disabled={disabled}
                onClick={() => {
                  close();
                  open();
                }}
                startIcon={<ExtensionOutlined />}
                sx={{ minHeight: 44, textTransform: "none" }}
              >
                Extensions
              </Button>
            </>
          )}
        </ReviewMoreActions>
      )}
    />
  );
}

export function ReviewBottomChrome(props: ReviewBottomChromeProps): React.JSX.Element {
  const { mode } = props;
  return (
    <>
      <Box
        data-mobile-backdrop-chrome="true"
        sx={{
          flexShrink: 0,
          borderTop: props.navigationInline ? 0 : 1,
          borderColor: "divider",
          bgcolor: "background.default",
        }}
      >
        {!props.navigationInline && (
          <ReviewTabStrip
            tabs={props.stripTabs}
            activeKey={props.activeTabKey}
            onActivate={props.onActivateTab}
            beforeTouchActivate={props.onBeforeTouchActivate}
            onClose={props.onRequestCloseTab}
            onCloseOthers={props.onRequestCloseOthers}
            onCloseAll={props.onRequestCloseAll}
            onTogglePin={props.onTogglePinTab}
            allowCloseActions={mode === "files"}
            allowReorder={mode === "files"}
            allowPin={mode === "files"}
            onReorder={props.onReorderTabs}
          />
        )}
        <Box
          component="nav"
          aria-label="Code Review controls"
          sx={{
            pb: BOTTOM_NAV_PADDING,
            // Keep the pager's bottom baseline while leaving room for the
            // context selector and 44px actions on a narrow phone.
            pl: "max(env(safe-area-inset-left, 0px), 4px)",
            pr: "max(env(safe-area-inset-right, 0px), 4px)",
            "@media (max-height: 500px) and (min-width: 600px)": {
              display: "flex",
              flexWrap: "wrap",
              alignItems: "center",
              "& > [data-review-file-controls]": { flex: "1 0 auto" },
              "& > [data-review-workbench]": { flex: "1 0 340px", minWidth: 0 },
            },
          }}
        >
          {!props.navigationInline && <ReviewFileControlsToolbar {...props} />}
          <ReviewWorkbenchBar {...props} />
        </Box>
      </Box>
      <Popover
        open={props.tabCloseRequest !== undefined}
        anchorEl={props.tabCloseRequest?.anchor}
        onClose={props.onDismissTabClose}
        anchorOrigin={{ vertical: "top", horizontal: "right" }}
        transformOrigin={{ vertical: "bottom", horizontal: "right" }}
        slotProps={{
          paper: {
            sx: {
              width: "min(300px, calc(100vw - 32px))",
              borderRadius: "12px",
            },
          },
        }}
      >
        <Box data-review-tab-close-confirm sx={{ p: 1.5 }}>
          <Typography variant="body2" fontWeight={700}>
            {props.tabCloseTitle}
          </Typography>
          <Typography variant="body2" color="text.secondary" sx={{ mt: 0.5 }}>
            {props.tabCloseDetail} Files and their contents are not deleted.
          </Typography>
          <Stack direction="row" spacing={1} justifyContent="flex-end" sx={{ mt: 1.5 }}>
            <Button
              size="small"
              color="inherit"
              onClick={props.onDismissTabClose}
              sx={{ textTransform: "none" }}
            >
              Cancel
            </Button>
            <Button
              size="small"
              color="error"
              variant="contained"
              startIcon={<Close />}
              onClick={props.onConfirmTabClose}
              sx={{ textTransform: "none" }}
            >
              {props.tabCloseAction}
            </Button>
          </Stack>
        </Box>
      </Popover>
    </>
  );
}

function ReviewWorkbenchBar(props: ReviewBottomChromeProps): React.JSX.Element {
  const {
    navigationInline,
    mode,
    repositoryBranch,
    changeCount,
    projectCodeContext,
    contextLabel,
    currentSession,
    currentProject,
    hasWorkspace,
    onOpenContextSwitcher,
    onActivateReviewMode,
  } = props;

  return (
    <Stack
      data-review-workbench
      direction="row"
      alignItems="center"
      spacing={0.5}
      sx={{
        px: 1,
        minHeight: 48,
        flexWrap: "wrap",
        "& .MuiIconButton-root": {
          width: "auto",
          height: "auto",
          minWidth: 48,
          minHeight: 48,
          p: 1,
          "& .MuiSvgIcon-root": { fontSize: "1.5rem" },
        },
      }}
    >
      <HintTooltip title="Agent">
        <IconButton
          data-mobile-open-agent="true"
          aria-label="Open Agent"
          onClick={() => {
            navigationHaptic();
            openMobileProduct("agent");
          }}
          sx={{ color: "text.secondary" }}
        >
          <ChatBubbleOutline />
        </IconButton>
      </HintTooltip>
      <ReviewContextButton
        branch={repositoryBranch}
        changes={changeCount}
        label={
          projectCodeContext
            ? `Open context. Current ${contextLabel.toLowerCase()} ${projectCodeContext.project}`
            : `Switch session. Current session ${currentSession?.title ?? "none"}`
        }
        title={
          projectCodeContext?.project ?? currentSession?.title ?? currentProject ?? "Choose context"
        }
        statusColor={
          projectCodeContext
            ? "primary.main"
            : currentSession
              ? sessionStatusColor(currentSession.status)
              : "text.disabled"
        }
        mark={serviceMark("session.review", currentSession?.id)}
        onOpen={onOpenContextSwitcher}
        subtitle={
          <>
            {projectCodeContext
              ? `${contextLabel} · ${projectCodeContext.project}`
              : currentProject
                ? `${contextLabel} · ${currentProject}`
                : hasWorkspace
                  ? "Loading session…"
                  : "Choose project or session"}
            {!navigationInline && repositoryBranch ? ` · ${repositoryBranch}` : ""}
          </>
        }
      />
      <ReviewModeSwitcher mode={mode} session={currentSession} onChange={onActivateReviewMode} />
      <ReviewWorkbenchExtensionsMenu {...props} />
    </Stack>
  );
}
