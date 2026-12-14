import { useLayoutEffect, useRef } from "react";
import { PromptDestinationContext, usePromptDestination, type PromptDestination } from "../prompt/nonMainSend";
import { AgentChangeNotice } from "../../agents/AgentsNavigation";
import { Box, Stack } from "@mui/material";
import { KeyboardDoubleArrowLeft, Refresh } from "@mui/icons-material";
import { ChromeAction, Notice, uiSize, useUiTokens } from "../../ui";
import { DesktopComposer } from "../DesktopComposer";
import { useDesktopWorkspace } from "../DesktopWorkspaceController";
import { paneChromeOwnsFocus } from "../verticalWorkspaceRegion";
import { useDesktopCommandActions } from "../commands/DesktopCommandProvider";
import { DESKTOP_SHORTCUTS } from "../commands/workspaceShortcuts";
import { desktopShortcutCaps } from "../commands/DesktopKeycap";
import { DesktopPromptRunConfigStrip } from "../prompt/DesktopPromptRunConfigStrip";
import { guardToolbarClick } from "../prompt/PromptChip";
import { useDesktopStage } from "./stageContext";
import { DesktopPromptTargetMenu } from "./DesktopStageMenus";
import { DesktopHeldPromptRows } from "./DesktopHeldPromptRows";
import { NonMainPromptConfirmation } from "../prompt/NonMainPromptConfirmation";
import type { SessionMeta } from "../../protocol";

function PromptEditor({ session }: { session: SessionMeta }) {
  const stage = useDesktopStage();
  return (
    <DesktopComposer
      sessionId={session.id}
      status={session.status}
      targetStore={stage.prompt.store}
      variant="column"
    />
  );
}

// Only the modal owns root-local state. Route requests through its committed
// context so switching roots invalidates even a retained confirmation callback.
function ConfirmationEndpoint({ endpoint }: { endpoint: React.RefObject<PromptDestination | null> }) {
  const destination = usePromptDestination();
  useLayoutEffect(() => {
    endpoint.current = destination;
    return () => { endpoint.current = null; };
  }, [destination, endpoint]);
  return null;
}

export function DesktopStagePrompt() {
  const endpoint = useRef<PromptDestination | null>(null);
  const stage = useDesktopStage();
  const tokens = useUiTokens();
  const workspace = useDesktopWorkspace();
  const promptFocused = paneChromeOwnsFocus(
    workspace.focusedPane,
    workspace.focusedRegion,
    "prompt",
  );
  const { execute } = useDesktopCommandActions();
  const target =
    stage.root && stage.prompt.bound ? stage.sessions.get(stage.prompt.bound.sessionId) : undefined;
  const show = stage.geometry.promptW > 0;
  // Keep the editor mounted during Zoom/Zen/Fold. A visibility change
  // never discards a draft, queue edit, Vim state or attachment encoding.
  if (!stage.hasPrompt) return null;
  const content = (
    <>
      <Box
        component="section"
        aria-label={target ? `Prompt for ${target.title}` : "Prompt target unavailable"}
        data-desktop-pane="prompt"
        data-cockpit-prompt-session={target?.id}
        data-desktop-pane-collapsed={show ? undefined : "true"}
        tabIndex={-1}
        hidden={!show}
        sx={{
          display: show ? "flex" : "none",
          flexDirection: "column",
          width: stage.geometry.promptW,
          contain: "layout style",
          minWidth: 0,
          minHeight: 0,
          flexShrink: 0,
          bgcolor: tokens.surface.canvas,
          overflow: "hidden",
        }}
      >
        <Stack
          data-desktop-pane-header
          direction="row"
          alignItems="center"
          gap={uiSize(3)}
          onClickCapture={guardToolbarClick}
          sx={{
            flexShrink: 0,
            height: uiSize(32),
            px: uiSize(6),
            borderBottom: `1px solid ${tokens.border.subtle}`,
            bgcolor: tokens.surface.subtle,
            minWidth: 0,
            overflowX: "auto",
          }}
        >
          <DesktopPromptTargetMenu />
          <Box sx={{ flex: 1, minWidth: 0 }} />
          <ChromeAction
            icon={<Refresh />}
            shortcut="␣TL"
            label="Reload focused session runtime"
            scope="region"
            inScope={promptFocused}
            disabled={!stage.focusedTab?.surface.sessionId}
            onClick={() => execute("topbar.reload", { anyScope: true })}
          />
          <ChromeAction
            icon={<KeyboardDoubleArrowLeft />}
            shortcut={desktopShortcutCaps(DESKTOP_SHORTCUTS.togglePrompt).join(" ")}
            label="Fold Prompt"
            scope="region"
            inScope={promptFocused}
            onClick={stage.togglePrompt}
          />
        </Stack>
        {target && <AgentChangeNotice key={target.id} session={target} />}
        {target && <DesktopPromptRunConfigStrip session={target} />}
        {target ? (
          <Box
            data-cockpit-prompt-editor
            sx={{ flex: 1, minHeight: 0, minWidth: 0, display: "flex", flexDirection: "column" }}
          >
            <DesktopHeldPromptRows key={`held:${target.id}`} sessionId={target.id} />
            <PromptEditor session={target} />
          </Box>
        ) : (
          <Notice tone="warning" title="Prompt target unavailable">
            {stage.prompt.state.pinned
              ? "Unlock the target or choose another session. Nothing will be sent to a substitute."
              : "Select a writable session pane."}
          </Notice>
        )}
      </Box>
    </>
  );
  const main = stage.root;
  if (!main) return content;
  const retargetMain = () => {
    const current = stage.prompt.store.get();
    if (current.bindingRevision !== stage.prompt.state.bindingRevision) return;
    const root = current.writableTargets.find((candidate) => candidate.sessionId === main.id);
    if (root) stage.prompt.select(root);
  };
  return (
    <>
      <NonMainPromptConfirmation
        key={main.id}
        main={main}
        target={target}
        sessions={stage.sessions}
        retargetMain={retargetMain}
        writable={(id) => stage.prompt.targets.some((candidate) => candidate.sessionId === id)}
      >
        <ConfirmationEndpoint endpoint={endpoint} />
      </NonMainPromptConfirmation>
      <PromptDestinationContext.Provider value={{
        main, target, retargetMain,
        request: (intent) => {
          const current = endpoint.current;
          return current?.main.id === main.id && current.request(intent);
        },
      }}>
        {content}
      </PromptDestinationContext.Provider>
    </>
  );
}
