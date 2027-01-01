import { uiSize } from "../../ui/tokens/designTokens";
import {
  AccountTreeOutlined,
  ChevronLeft,
  ChevronRight,
  Close,
  FolderOutlined,
} from "@mui/icons-material";
import {
  Alert,
  Box,
  Button,
  Divider,
  IconButton,
  ListItemButton,
  ListItemText,
  Stack,
  Typography,
} from "@mui/material";
import type { RefObject } from "react";
import { mobileNativeYScrollSx } from "../../mobileNativeOverflow";
import type { SessionMeta } from "../../protocol";
import { ReviewDirectorySetting } from "../../ReviewDirectorySetting";
import { type ReviewContextProject, reviewSessionProject } from "../../review/reviewContextModel";
import { SegmentedTabs } from "../../SegmentedTabs";
import { sessionExecution } from "../../sessionExecution";
import { Sheet } from "../../Sheet";
import { ReviewProjectCheckoutRow } from "./ReviewProjectCheckoutRow";

export function sessionStatusColor(status: SessionMeta["status"]): string {
  switch (status) {
    case "running":
    case "busy":
      return "success.main";
    case "starting":
      return "warning.main";
    case "crashed":
      return "error.main";
    default:
      return "text.disabled";
  }
}

export function ContextSessionRow({
  session,
  selected,
  onPick,
  showWorktree = true,
}: {
  session: SessionMeta;
  selected: boolean;
  onPick: () => void;
  showWorktree?: boolean;
}): React.JSX.Element {
  const execution = sessionExecution(session);
  return (
    <ListItemButton
      selected={selected}
      onClick={onPick}
      sx={{
        minHeight: 64,
        px: 1.25,
        py: 0.75,
        borderRadius: 1.5,
        gap: 1.25,
      }}
    >
      <Box
        aria-label={`${session.status} session`}
        sx={{
          width: uiSize(8),
          height: uiSize(8),
          flex: "0 0 auto",
          borderRadius: "50%",
          bgcolor: sessionStatusColor(session.status),
        }}
      />
      <Box sx={{ flex: 1, minWidth: 0 }}>
        <Stack direction="row" spacing={0.75} alignItems="baseline">
          <Typography variant="body2" fontWeight={selected ? 700 : 600} noWrap>
            {session.title}
          </Typography>
          {selected && (
            <Typography variant="caption" color="primary.main">
              Current
            </Typography>
          )}
        </Stack>
        <Typography variant="caption" color="text.secondary" noWrap>
          {execution.machineId ?? (execution.state === "unavailable" ? "Unavailable" : "local")} ·{" "}
          {session.provider} · {reviewSessionProject(session)}
        </Typography>
        {showWorktree && (
          <Typography variant="caption" color="text.disabled" sx={{ display: "block" }} noWrap>
            {execution.cwd.replace(/\/+$/, "").split("/").at(-1) || execution.cwd}
          </Typography>
        )}
      </Box>
      <ChevronRight color="disabled" fontSize="small" />
    </ListItemButton>
  );
}

export interface BoundReviewContextItem {
  value: string;
  context?: { title: string; cwd?: string } | undefined;
  error?: string | undefined;
}

export interface ReviewContextSheetProps {
  open: boolean;
  onClose: () => void;
  directoryEditing: boolean;
  onDirectoryEditingChange: (editing: boolean) => void;
  onUseDefaultDirectory: () => void;
  currentDirectory: string | undefined;
  sessionListRef: RefObject<HTMLDivElement | null>;
  contextError: string | undefined;
  onClearContextError: () => void;
  contextTab: "sessions" | "projects";
  onContextTabChange: (tab: "sessions" | "projects") => void;
  boundContexts: readonly BoundReviewContextItem[];
  viewedContext: string | undefined;
  currentSession: SessionMeta | undefined;
  sessionBindings: readonly string[] | undefined;
  projectCodeContext:
    | {
        sessionId: string;
        title?: string | undefined;
        workspaceId?: string | undefined;
        machineId?: string | undefined;
      }
    | undefined;
  workspaceCwd: string | undefined;
  repositoryBranch: string | undefined;
  activeSessionId: string | null | undefined;
  sessions: readonly SessionMeta[];
  linkedSessions: readonly SessionMeta[];
  contextProjects: readonly ReviewContextProject[];
  selectedContextProject: ReviewContextProject | undefined;
  currentContextProject: ReviewContextProject | undefined;
  onSelectContextProjectKey: (key: string | undefined) => void;
  onOpenBoundContext: (value: string) => void;
  onBindContext: (sessionId: string, context: string) => void;
  onUnbindContext: (sessionId: string, context: string) => void;
  onSwitchSession: (session: SessionMeta) => void;
  onOpenLinkedSession: (session: SessionMeta) => void;
  onOpenProjectTarget: (project: ReviewContextProject) => void;
}

function ReviewBoundContextsSection({
  boundContexts,
  viewedContext,
  currentSession,
  sessionBindings,
  projectTitle,
  onOpenBoundContext,
  onBindContext,
  onUnbindContext,
}: {
  boundContexts: readonly BoundReviewContextItem[];
  viewedContext: string | undefined;
  currentSession: SessionMeta | undefined;
  sessionBindings: readonly string[] | undefined;
  projectTitle: string | undefined;
  onOpenBoundContext: (value: string) => void;
  onBindContext: (sessionId: string, context: string) => void;
  onUnbindContext: (sessionId: string, context: string) => void;
}): React.JSX.Element | null {
  if (boundContexts.length === 0 && !viewedContext) return null;
  return (
    <Stack spacing={1}>
      {boundContexts.length > 0 && (
        <Stack spacing={0.5}>
          <Typography
            variant="overline"
            color="text.secondary"
            sx={{ px: 1.25, fontWeight: 700, letterSpacing: "0.09em" }}
          >
            Bound repositories
          </Typography>
          {boundContexts.map(({ value, context, error }) => (
            <Stack key={value} direction="row" alignItems="center">
              <ListItemButton
                data-review-binding={value}
                disabled={!context}
                selected={viewedContext === value}
                onClick={() => onOpenBoundContext(value)}
                sx={{ minHeight: 44, borderRadius: 1.5, px: 1.25 }}
              >
                <ListItemText
                  primary={context?.title ?? value}
                  secondary={error ?? context?.cwd}
                  primaryTypographyProps={{ noWrap: true }}
                  secondaryTypographyProps={{ noWrap: true }}
                />
              </ListItemButton>
              <IconButton
                size="small"
                aria-label={`Unbind ${context?.title ?? value}`}
                onClick={() => {
                  if (currentSession) onUnbindContext(currentSession.id, value);
                }}
              >
                <Close fontSize="small" />
              </IconButton>
            </Stack>
          ))}
        </Stack>
      )}
      {currentSession && viewedContext && !sessionBindings?.includes(viewedContext) && (
        <Button
          data-review-bind-current
          onClick={() => onBindContext(currentSession.id, viewedContext)}
        >
          {`Bind ${projectTitle ?? "this context"} to this session`}
        </Button>
      )}
    </Stack>
  );
}

function ReviewContextSessionsTab({
  currentSession,
  linkedSessions,
  sessions,
  activeSessionId,
  projectSessionId,
  onSwitchSession,
  onOpenLinkedSession,
}: {
  currentSession: SessionMeta | undefined;
  linkedSessions: readonly SessionMeta[];
  sessions: readonly SessionMeta[];
  activeSessionId: string | null | undefined;
  projectSessionId: string | undefined;
  onSwitchSession: (session: SessionMeta) => void;
  onOpenLinkedSession: (session: SessionMeta) => void;
}): React.JSX.Element {
  return (
    <Stack spacing={1.5}>
      {currentSession && (
        <Stack spacing={0.5}>
          <Typography
            variant="overline"
            color="text.secondary"
            sx={{ px: 1.25, fontWeight: 700, letterSpacing: "0.09em" }}
          >
            Current session
          </Typography>
          <ContextSessionRow
            session={currentSession}
            selected
            onPick={() => onSwitchSession(currentSession)}
          />
        </Stack>
      )}
      {linkedSessions.length > 0 && (
        <Stack spacing={0.5}>
          <Typography
            variant="overline"
            color="text.secondary"
            sx={{ px: 1.25, fontWeight: 700, letterSpacing: "0.09em" }}
          >
            Linked sessions
          </Typography>
          <Stack divider={<Divider flexItem />}>
            {linkedSessions.map((session) => (
              <ContextSessionRow
                key={session.id}
                session={session}
                selected={projectSessionId === session.id}
                onPick={() => onOpenLinkedSession(session)}
              />
            ))}
          </Stack>
        </Stack>
      )}
      {sessions.some((session) => session.id !== activeSessionId) && (
        <Stack spacing={0.5}>
          <Typography
            variant="overline"
            color="text.secondary"
            sx={{ px: 1.25, fontWeight: 700, letterSpacing: "0.09em" }}
          >
            {currentSession ? "Other sessions" : "Sessions"}
          </Typography>
          <Stack divider={<Divider flexItem />}>
            {sessions
              .filter((session) => session.id !== activeSessionId)
              .map((session) => (
                <ContextSessionRow
                  key={session.id}
                  session={session}
                  selected={false}
                  onPick={() => onSwitchSession(session)}
                />
              ))}
          </Stack>
        </Stack>
      )}
    </Stack>
  );
}

function ReviewContextProjectDetail({
  project,
  projectCodeContext,
  workspaceCwd,
  repositoryBranch,
  activeSessionId,
  onBack,
  onOpenProjectTarget,
  onSwitchSession,
}: {
  project: ReviewContextProject;
  projectCodeContext: ReviewContextSheetProps["projectCodeContext"];
  workspaceCwd: string | undefined;
  repositoryBranch: string | undefined;
  activeSessionId: string | null | undefined;
  onBack: () => void;
  onOpenProjectTarget: (project: ReviewContextProject) => void;
  onSwitchSession: (session: SessionMeta) => void;
}): React.JSX.Element {
  return (
    <Stack spacing={1.25}>
      <ListItemButton
        onClick={onBack}
        sx={{ alignSelf: "flex-start", minHeight: 44, borderRadius: 2 }}
      >
        <ChevronLeft sx={{ mr: 0.75 }} />
        <Typography variant="body2" fontWeight={650}>
          All projects
        </Typography>
      </ListItemButton>
      {project.registeredWorkspace && (
        <ReviewProjectCheckoutRow
          workspace={project.registeredWorkspace}
          selected={
            projectCodeContext?.workspaceId === project.registeredWorkspace.id &&
            projectCodeContext.machineId === project.machineId
          }
          onOpen={() => onOpenProjectTarget(project)}
        />
      )}
      {project.worktrees.length > 0 && (
        <Typography
          variant="overline"
          color="text.secondary"
          sx={{ px: 1.25, fontWeight: 700, letterSpacing: "0.09em" }}
        >
          Session worktrees
        </Typography>
      )}
      {project.worktrees.map((worktree) => {
        const currentWorktree = worktree.path === workspaceCwd;
        const label = currentWorktree && repositoryBranch ? repositoryBranch : worktree.label;
        const onlySession = worktree.sessions.length === 1 ? worktree.sessions[0] : undefined;
        return (
          <Stack key={worktree.key} spacing={0.375}>
            <ListItemButton
              data-review-worktree
              selected={currentWorktree}
              onClick={() => {
                const latest = worktree.sessions[0];
                if (latest) onSwitchSession(latest);
              }}
              sx={{ minHeight: 48, px: 1.25, py: 0.75, borderRadius: 1.5 }}
            >
              <AccountTreeOutlined color="primary" sx={{ mr: 1.25 }} />
              <Box sx={{ flex: 1, minWidth: 0 }}>
                <Typography variant="body2" fontWeight={700} noWrap>
                  {label}
                </Typography>
                <Typography variant="caption" color="text.secondary" noWrap>
                  {onlySession
                    ? `Open worktree · ${onlySession.title}`
                    : `Open worktree · ${worktree.sessions.length} sessions`}
                </Typography>
                <Typography
                  variant="caption"
                  color="text.disabled"
                  sx={{ display: "block" }}
                  noWrap
                >
                  {worktree.path}
                </Typography>
              </Box>
              <ChevronRight color="disabled" fontSize="small" />
            </ListItemButton>
            {worktree.sessions.length > 1 && (
              <Stack
                sx={{ ml: 2.25, borderLeft: 1, borderColor: "divider" }}
                divider={<Divider flexItem />}
              >
                {worktree.sessions.map((session) => (
                  <ContextSessionRow
                    key={session.id}
                    session={session}
                    selected={session.id === activeSessionId}
                    showWorktree={false}
                    onPick={() => onSwitchSession(session)}
                  />
                ))}
              </Stack>
            )}
          </Stack>
        );
      })}
    </Stack>
  );
}

function ReviewContextProjectsList({
  contextProjects,
  currentContextProjectKey,
  onSelectContextProjectKey,
}: {
  contextProjects: readonly ReviewContextProject[];
  currentContextProjectKey: string | undefined;
  onSelectContextProjectKey: (key: string | undefined) => void;
}): React.JSX.Element {
  return (
    <Stack spacing={0.5}>
      <Typography
        variant="overline"
        color="text.secondary"
        sx={{ px: 1.25, fontWeight: 700, letterSpacing: "0.09em" }}
      >
        Registered projects
      </Typography>
      <Stack divider={<Divider flexItem />}>
        {contextProjects.map((project) => {
          const selected = project.key === currentContextProjectKey;
          return (
            <ListItemButton
              key={project.key}
              selected={selected}
              onClick={() => onSelectContextProjectKey(project.key)}
              sx={{ minHeight: 64, px: 1.25, borderRadius: 1.5 }}
            >
              <FolderOutlined color={selected ? "primary" : "disabled"} sx={{ mr: 1.25 }} />
              <Box sx={{ flex: 1, minWidth: 0 }}>
                <Typography variant="body2" fontWeight={650} noWrap>
                  {project.label}
                </Typography>
                <Typography variant="caption" color="text.secondary" noWrap>
                  {project.machineId} · {project.worktrees.length} worktree
                  {project.worktrees.length === 1 ? "" : "s"} · {project.sessions.length} session
                  {project.sessions.length === 1 ? "" : "s"}
                </Typography>
                {contextProjects.some(
                  (other) => other.key !== project.key && other.label === project.label,
                ) && (
                  <Typography
                    variant="caption"
                    color="text.disabled"
                    noWrap
                    sx={{ display: "block" }}
                  >
                    {project.registeredWorkspace?.canonicalPath ?? project.worktrees[0]?.path}
                  </Typography>
                )}
              </Box>
              <ChevronRight color="disabled" fontSize="small" />
            </ListItemButton>
          );
        })}
      </Stack>
    </Stack>
  );
}

export function ReviewContextSheet(props: ReviewContextSheetProps): React.JSX.Element {
  const {
    open,
    onClose,
    directoryEditing,
    onDirectoryEditingChange,
    onUseDefaultDirectory,
    currentDirectory,
    sessionListRef,
    contextError,
    onClearContextError,
    contextTab,
    onContextTabChange,
    selectedContextProject,
    currentContextProject,
    contextProjects,
    onSelectContextProjectKey,
  } = props;

  return (
    <Sheet
      open={open}
      onClose={onClose}
      title={directoryEditing ? "Review defaults" : (selectedContextProject?.label ?? "Context")}
      forceSheet
      cover
      portal
    >
      <Stack
        ref={sessionListRef}
        data-review-context-list
        spacing={1.5}
        sx={{
          // DetentSheet reserves 76px + safe-area for its generic floating
          // footer. This list owns its own Close-island scroll clearance,
          // so extend through that reservation instead of rendering both
          // clearances as one empty band below the session rows.
          height: "calc(100dvh - 148px + 76px + env(safe-area-inset-bottom, 0px))",
          mb: "calc(-76px - env(safe-area-inset-bottom, 0px))",
          minHeight: 0,
          ...mobileNativeYScrollSx,
          pb: "calc(88px + env(safe-area-inset-bottom, 0px))",
        }}
      >
        <ReviewDirectorySetting
          onUseDefault={onUseDefaultDirectory}
          onEditingChange={onDirectoryEditingChange}
          currentDirectory={currentDirectory}
        />
        {!directoryEditing && (
          <>
            <Divider />
            {contextError && (
              <Alert severity="error" onClose={onClearContextError}>
                {contextError}
              </Alert>
            )}
            {!selectedContextProject && (
              <SegmentedTabs
                rootProps={{ "data-mobile-context-tabs": "" }}
                aria-label="Context views"
                value={contextTab}
                onChange={onContextTabChange}
                sx={{ mx: 0.75, width: "auto" }}
                options={[
                  { value: "sessions", label: "Sessions" },
                  { value: "projects", label: "Projects" },
                ]}
              />
            )}
            <ReviewBoundContextsSection
              boundContexts={props.boundContexts}
              viewedContext={props.viewedContext}
              currentSession={props.currentSession}
              sessionBindings={props.sessionBindings}
              projectTitle={props.projectCodeContext?.title}
              onOpenBoundContext={props.onOpenBoundContext}
              onBindContext={props.onBindContext}
              onUnbindContext={props.onUnbindContext}
            />
            {!selectedContextProject && contextTab === "sessions" && (
              <ReviewContextSessionsTab
                currentSession={props.currentSession}
                linkedSessions={props.linkedSessions}
                sessions={props.sessions}
                activeSessionId={props.activeSessionId}
                projectSessionId={props.projectCodeContext?.sessionId}
                onSwitchSession={props.onSwitchSession}
                onOpenLinkedSession={props.onOpenLinkedSession}
              />
            )}
            {!selectedContextProject && contextTab === "projects" && (
              <ReviewContextProjectsList
                contextProjects={contextProjects}
                currentContextProjectKey={currentContextProject?.key}
                onSelectContextProjectKey={onSelectContextProjectKey}
              />
            )}
            {selectedContextProject && (
              <ReviewContextProjectDetail
                project={selectedContextProject}
                projectCodeContext={props.projectCodeContext}
                workspaceCwd={props.workspaceCwd}
                repositoryBranch={props.repositoryBranch}
                activeSessionId={props.activeSessionId}
                onBack={() => onSelectContextProjectKey(undefined)}
                onOpenProjectTarget={props.onOpenProjectTarget}
                onSwitchSession={props.onSwitchSession}
              />
            )}
            {contextTab === "sessions" && props.sessions.length === 0 && (
              <Typography
                color="text.secondary"
                variant="body2"
                sx={{ py: 3, textAlign: "center" }}
              >
                No sessions yet
              </Typography>
            )}
          </>
        )}
      </Stack>
    </Sheet>
  );
}
