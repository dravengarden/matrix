import { heldReason, serviceMark } from "../service/serviceFunctions";
import { cssTint, tokenVar } from "../ui/themes/variables";
import {
  AccountTreeOutlined,
  RateReviewOutlined,
  SendOutlined,
  ChecklistOutlined,
  LayersOutlined,
  EditNoteOutlined,
  EditOutlined,
  Pause,
} from "@mui/icons-material";
import { Box, Button, ButtonBase, Chip, Typography } from "@mui/material";
import type { ReactNode, RefObject } from "react";
import { OPEN_BACKGROUND_TASKS_EVENT } from "../backgroundTaskInspectorState";
import { desktopSize } from "../surface/desktopSize";
import { useSessionTasksAvailability } from "../tasks/taskEvents";
import { isBareEscape, uiSize, useUiTokens } from "../ui";
import { UI_ICON, UI_TYPE } from "../ui/tokens/designTokens";
import { requestDesktopEditorInsert } from "./editorInsert";
import { PromptChip } from "./prompt/PromptChip";
import { type CompanionTab, promptWorkbenchMode } from "./prompt/promptCompanionModel";
import { isKeyOwnedElsewhere } from "./commands/desktopKeyOwnership";
import {
  type StagedReviewComment,
  submitReviewCommentsToPrompt,
  useReviewComments,
  useReviewCommentsUnsaved,
} from "./review/reviewCommentsStore";

function ReviewCommentsTray({
  sessionId,
  comments,
  unsaved,
  onFocusPrompt,
}: {
  sessionId: string;
  comments: readonly StagedReviewComment[];
  unsaved: boolean;
  onFocusPrompt: () => "focused" | "deferred" | void;
}): React.JSX.Element | null {
  if (comments.length === 0) return null;
  const submit = (): void => {
    submitReviewCommentsToPrompt(sessionId, onFocusPrompt);
  };
  return (
    <Box
      data-desktop-review-notes-strip
      sx={(theme) => ({
        display: "flex",
        alignItems: "center",
        gap: 0.75,
        px: 1.25,
        py: 0.5,
        borderBottom: 1,
        borderColor: "divider",
        bgcolor: cssTint(tokenVar("accent.solid"), theme.palette.mode === "dark" ? 0.08 : 0.04),
        flexShrink: 0,
      })}
    >
      <RateReviewOutlined sx={{ fontSize: UI_ICON.xs, color: "primary.main", flexShrink: 0 }} />
      <Typography variant="caption" noWrap sx={{ flex: 1, fontWeight: 600 }}>
        {comments.length === 1
          ? "1 staged review note"
          : `${String(comments.length)} staged review notes`}
      </Typography>
      {unsaved && (
        <Chip
          size="small"
          label="Memory only"
          color="warning"
          variant="outlined"
          sx={{ height: uiSize(18), fontSize: UI_TYPE.xs, flexShrink: 0 }}
        />
      )}
      <Button
        size="small"
        variant="text"
        data-desktop-review-notes-submit
        onClick={submit}
        startIcon={<SendOutlined sx={{ fontSize: `${UI_ICON.xs} !important` }} />}
        sx={{ textTransform: "none", fontSize: UI_TYPE.sm, py: 0.15, minHeight: desktopSize(24) }}
      >
        Add to Prompt
      </Button>
    </Box>
  );
}

function TasksPulseCard({ sessionId }: { sessionId: string }): React.JSX.Element | null {
  const tasks = useSessionTasksAvailability(sessionId);
  if (!tasks.hasTasks) return null;
  const parts: string[] = [];
  if (tasks.needsYouCount > 0) parts.push(`${String(tasks.needsYouCount)} needs you`);
  if (tasks.activeCount > 0) parts.push(`${String(tasks.activeCount)} running`);
  if (tasks.failedUnseenCount > 0) parts.push(`${String(tasks.failedUnseenCount)} failed`);
  const tone =
    tasks.needsYouCount > 0
      ? "warning.main"
      : tasks.failedUnseenCount > 0
        ? "error.main"
        : tasks.activeCount > 0
          ? tokenVar("accent.fg")
          : "text.secondary";
  return (
    <ButtonBase
      data-desktop-companion-tasks-pulse
      onClick={(): void => {
        // Use the session-scoped Background Tasks opener (`␣G`) so a folded
        // work pane unfolds and receives focus instead of switching silently.
        globalThis.dispatchEvent(
          new CustomEvent(OPEN_BACKGROUND_TASKS_EVENT, { detail: { sessionId } }),
        );
      }}
      sx={{
        width: "100%",
        px: 1.25,
        py: 0.85,
        gap: 0.75,
        justifyContent: "flex-start",
        textAlign: "left",
        borderBottom: 1,
        borderColor: "divider",
        transition: "background-color 120ms ease",
        "&:hover": { bgcolor: "action.hover" },
      }}
    >
      <AccountTreeOutlined sx={{ fontSize: UI_ICON.xs, color: tone, flexShrink: 0 }} />
      <Box sx={{ flex: 1, minWidth: 0 }}>
        <Typography
          variant="caption"
          sx={{ display: "block", fontWeight: 650, color: "text.primary", lineHeight: 1.2 }}
        >
          Background tasks
        </Typography>
        <Typography
          variant="caption"
          noWrap
          sx={{ display: "block", color: tone, fontSize: UI_TYPE.xs }}
        >
          {parts.length > 0 ? parts.join(" · ") : "History available · ␣G"}
        </Typography>
      </Box>
    </ButtonBase>
  );
}

function CompanionTabs({
  sessionId,
  planOpen,
  hasPlan,
  planCount,
  queueCount,
  draftCount,
  paused,
  tab,
  toggle,
  onFocusPrompt,
  hasUnsentPrompt,
}: {
  planOpen: boolean;
  hasPlan: boolean;
  planCount?: string | undefined;
  /** Displayed Queue rows, not the outgoing head in Conversation. */
  queueCount: number;
  draftCount: number;
  paused: boolean;
  sessionId: string;
  tab: CompanionTab | null;
  toggle: (kind: CompanionTab) => void;
  onFocusPrompt: () => "focused" | "deferred" | void;
  hasUnsentPrompt: boolean;
}) {
  return (
    <Box
      role="group"
      aria-label="Prompt companions"
      sx={{
        display: "flex",
        alignItems: "center",
        gap: uiSize(3),
        px: uiSize(6),
        minHeight: uiSize(30),
        minWidth: 0,
        overflowX: "auto",
        flexWrap: "nowrap",
      }}
    >
      {tab !== null && (
        // The real composer is hidden while browsing. This visible return
        // affordance is its focus entry for the existing workspace command
        // host (␣I and the pending list's Esc/h). Focusing it opens the
        // mounted composer; the companion hook then focuses CM6.
        <PromptChip
          data-desktop-region="prompt.composer"
          data-desktop-compose-return
          onFocus={() => onFocusPrompt()}
          spec={{
            id: "companion-compose",
            label: hasUnsentPrompt
              ? "Return to Composer (Insert) · unsent prompt"
              : "Return to Composer (Insert)",
            icon: (
              <>
                <EditOutlined />
                {hasUnsentPrompt && (
                  <Box
                    component="span"
                    aria-hidden
                    data-desktop-unsent-prompt
                    sx={{
                      width: uiSize(5),
                      height: uiSize(5),
                      flexShrink: 0,
                      borderRadius: "50%",
                      bgcolor: tokenVar("accent.solid"),
                    }}
                  />
                )}
              </>
            ),
            path: "I",
            ghost: true,
            onClick: () => {
              if (onFocusPrompt() !== "deferred") requestAnimationFrame(requestDesktopEditorInsert);
            },
          }}
        />
      )}
      <PromptChip
        spec={{
          id: "companion-plan",
          label: "Plan · completed / total steps",
          icon: <ChecklistOutlined />,
          reading: planCount ?? "0/0",
          path: "L",
          ghost: true,
          active: planOpen,
          disabled: !hasPlan,
          onClick: () => toggle("plan"),
        }}
        aria-expanded={planOpen}
      />
      <PromptChip
        spec={{
          id: "companion-queue",
          label: paused ? "Queue · automatic drain paused" : "Queue · messages waiting",
          icon: paused ? <Pause /> : <LayersOutlined />,
          reading: String(queueCount),
          path: "Q",
          ghost: true,
          active: tab === "queued",
          onClick: () => toggle("queued"),
        }}
        data-desktop-collapse-toggle="queued"
        aria-expanded={tab === "queued"}
      />
      <PromptChip
        spec={{
          id: "companion-drafts",
          label: "Drafts · saved prompts",
          icon: <EditNoteOutlined />,
          reading: String(draftCount),
          path: "D",
          ghost: true,
          active: tab === "draft",
          onClick: () => toggle("draft"),
        }}
        data-desktop-collapse-toggle="draft"
        aria-expanded={tab === "draft"}
        {...serviceMark("composer.drafts", sessionId)}
      />
    </Box>
  );
}

function PlanCompanion({
  open,
  onToggle,
  onClose,
  children,
}: {
  open: boolean;
  onToggle: () => void;
  onClose: () => void;
  children: ReactNode;
}) {
  return (
    <Box
      data-desktop-region="prompt.plan"
      data-desktop-claims="Esc"
      tabIndex={-1}
      hidden={!open}
      onKeyDown={(event) => {
        if (
          event.defaultPrevented ||
          !isBareEscape(event.nativeEvent) ||
          isKeyOwnedElsewhere(event.nativeEvent, {
            owner: event.currentTarget,
            appLevelKey: "Esc",
          })
        )
          return;
        event.preventDefault();
        event.stopPropagation();
        onClose();
      }}
      sx={{
        display: open ? "flex" : "none",
        flexDirection: "column",
        flex: 1,
        minHeight: 0,
        overflow: "hidden",
      }}
    >
      {/* Legacy central command host uses these precise toggle labels.
        This adapter is never painted or in the tab order. */}
      <button
        hidden
        tabIndex={-1}
        aria-label={open ? "Collapse plan" : "Expand plan"}
        onClick={onToggle}
      />
      <Box sx={{ flex: 1, minHeight: 0, overflowY: "auto" }}>{children}</Box>
    </Box>
  );
}

/** Compose and companion browsing trade the full pane. Editing replaces
 * both bodies with its breadcrumb/editor, without remounting New Prompt. */
export function DesktopPromptCompanionLayout({
  sessionId,
  containerRef,
  planSlot,
  pendingSlot,
  onFocusPrompt,
  onReturnToCompose,
  children,
  tab,
  toggle,
  editing,
  hasUnsentPrompt,
  planCount,
  queueCount,
  draftCount,
  paused,
}: {
  sessionId: string;
  containerRef: RefObject<HTMLDivElement | null>;
  planSlot?: ReactNode;
  pendingSlot: ReactNode;
  onFocusPrompt: () => "focused" | "deferred" | void;
  onReturnToCompose: () => void;
  children: ReactNode;
  tab: CompanionTab | null;
  toggle: (kind: CompanionTab) => void;
  editing: boolean;
  hasUnsentPrompt: boolean;
  planCount?: string | undefined;
  queueCount: number;
  draftCount: number;
  paused: boolean;
}): React.JSX.Element {
  const tokens = useUiTokens();
  const comments = useReviewComments(sessionId);
  const commentsUnsaved = useReviewCommentsUnsaved(sessionId);
  const mode = promptWorkbenchMode(tab === "draft" && heldReason("composer.drafts", sessionId) ? null : tab, editing);
  const browsing = mode === "browse";
  const planOpen = browsing && tab === "plan" && !!planSlot;
  return (
    <Box
      ref={containerRef}
      data-desktop-prompt-layout="stack"
      data-desktop-prompt-state={mode}
      sx={{
        flex: 1,
        minHeight: 0,
        minWidth: 0,
        display: "flex",
        flexDirection: "column",
        overflow: "hidden",
      }}
    >
      <Box
        data-ui-prompt-companion
        hidden={editing}
        sx={{
          display: editing ? "none" : "block",
          flexShrink: 0,
          minHeight: 0,
          bgcolor: tokens.surface.subtle,
          borderBottom: `1px solid ${tokens.border.subtle}`,
        }}
      >
        <CompanionTabs
          sessionId={sessionId}
          planOpen={planOpen}
          hasPlan={!!planSlot}
          planCount={planCount}
          queueCount={queueCount}
          draftCount={draftCount}
          paused={paused}
          tab={browsing ? tab : null}
          toggle={toggle}
          hasUnsentPrompt={hasUnsentPrompt}
          onFocusPrompt={onReturnToCompose}
        />
        <ReviewCommentsTray
          sessionId={sessionId}
          comments={comments}
          unsaved={commentsUnsaved}
          onFocusPrompt={onFocusPrompt}
        />
        <TasksPulseCard sessionId={sessionId} />
      </Box>
      <Box
        data-desktop-prompt-companion-slot
        hidden={!browsing}
        sx={{
          display: browsing ? "flex" : "none",
          flexDirection: "column",
          flex: 1,
          minHeight: 0,
          minWidth: 0,
          overflow: "hidden",
        }}
      >
        {Boolean(planSlot) && (
          <PlanCompanion
            open={planOpen}
            onToggle={() => toggle("plan")}
            onClose={onReturnToCompose}
          >
            {planSlot}
          </PlanCompanion>
        )}
        {pendingSlot}
      </Box>
      <Box
        data-desktop-prompt-canvas-slot
        hidden={browsing}
        sx={{
          flex: 1,
          minWidth: 0,
          minHeight: 0,
          display: browsing ? "none" : "flex",
          flexDirection: "column",
          overflow: "hidden",
        }}
      >
        {children}
      </Box>
    </Box>
  );
}
