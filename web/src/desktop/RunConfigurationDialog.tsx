import { Box, Divider } from "@mui/material";
import { memo, useRef, useState } from "react";
import { SessionToolsSection } from "../AgentToolsPanel";
import { useVisibleClockMs } from "../cache/PromptCacheSections";
import { ConfigRevertBack } from "../ConfigRevertBack";
import type { ConfigOption, SessionMeta, Status } from "../protocol";
import type { ProviderConfigOptionPresentation } from "../providerConfigOptions";
import { runConfigPresets } from "../runConfigPresets";
import { SessionAccountDetails } from "../SessionAccountDetails";
import { SessionContextSettings } from "../SessionContextSettings";
import { SessionPromptCacheCard } from "../SessionPromptCacheCard";
import { SessionSupervisorSettings } from "../supervisor/SessionSupervisorSettings";
import { heldOption, HeldOptions, OptionGate, optionsWithNotice } from "../service/OptionGate";
import { ServiceGate } from "../service/ServiceGate";
import { heldReason } from "../service/serviceFunctions";
import type { SessionSettingsFocus } from "../sessionSettingsOpen";
import { UI_ICON, UI_TYPE, UI_WEIGHT, uiSize } from "../ui/tokens/designTokens";
import { DesktopDelegatedQuestions, useDesktopDelegatedQuestionCount } from "./attention";
import { RunConfigCacheConfirm } from "./runConfig/RunConfigCacheConfirm";
import { runConfigContextSx } from "./runConfig/runConfigContextStyles";
import { runConfigCacheSummary } from "./runConfig/runConfigFacts";
import { runConfigToolsSx } from "./runConfig/runConfigToolsStyles";
import { useRunConfigDetails } from "./runConfig/useRunConfigDetails";
import { useRunConfigDisclosure } from "./runConfig/useRunConfigDisclosure";
import { useRunConfigDraft } from "./runConfig/useRunConfigDraft";
import { RunConfigurationDialogView } from "./RunConfigurationDialogView";
import { useRunConfigKeyboard } from "./runConfigNavigation";
import { useDesktopSessionById } from "./useDesktopStoreControllers";

export {
  RunConfigurationDialogView,
  type RunConfigurationDialogViewProps,
} from "./RunConfigurationDialogView";

interface RunConfigProps {
  onClose: () => void;
  sessionId: string;
  session: SessionMeta | undefined;
  status: Status;
  dead: boolean;
  options: readonly ConfigOption[];
  optionPresentations: ReadonlyMap<string, ProviderConfigOptionPresentation>;
  /** Replace or fork opens on its form in the Context pane. */
  initialFocus?: SessionSettingsFocus;
}

export function RunConfigurationDialog({
  open,
  initialFocus = "agent",
  ...props
}: RunConfigProps & { open: boolean }): React.JSX.Element | null {
  if (!open) return null;
  return <RunConfigurationDialogContent {...props} initialFocus={initialFocus} />;
}

// Header context, cache and draft updates must not repaint independent panes.
const ContextSettings = memo(SessionContextSettings);
const Tools = memo(SessionToolsSection);

function RunConfigContextBody({
  sessionId,
  liveSession,
  cacheOpen,
  onPolicyChange,
  onNavigateToDefaults,
  disclosureRef, onDisclosureChange, footerTarget,
}: {
  sessionId: string;
  liveSession: SessionMeta | undefined;
  cacheOpen: boolean;
  onPolicyChange: () => void;
  onNavigateToDefaults: () => void;
  disclosureRef: React.RefObject<(() => void) | null>;
  onDisclosureChange: (open: boolean) => void;
  footerTarget: HTMLElement | null;
}): React.JSX.Element {
  return (
    <>
      <div data-desktop-keys="own" data-run-config-questions>
        <DesktopDelegatedQuestions sessionId={sessionId} />
      </div>
      {cacheOpen && (
        <>
          <Box id="run-config-cache-details"><SessionPromptCacheCard
            sessionId={sessionId}
            onPolicyChange={onPolicyChange}
            onNavigateToDefaults={onNavigateToDefaults}
          /></Box>
          {liveSession && <Divider />}
        </>
      )}
      {liveSession && (
        <Box data-run-config-context-settings sx={runConfigContextSx}>
          <ServiceGate fn="session.fork" session={sessionId} offers={liveSession} block>
            <ContextSettings session={liveSession} inlineLinks disclosureRef={disclosureRef} onDisclosureChange={onDisclosureChange} footerTarget={footerTarget} />
          </ServiceGate>
          <Divider />
          <ServiceGate fn="session.tools" session={sessionId} block>
            <SessionSupervisorSettings sessionId={sessionId} desktop />
          </ServiceGate>
        </Box>
      )}
    </>
  );
}

/** Account state and Back remain actual shared controls. Only their
 * Desktop Run Config presentation is compact; identity is also in the header. */
function RunConfigAgentDetails({
  session,
  sessionId,
  options,
  unsaved,
}: {
  session: SessionMeta | undefined;
  sessionId: string;
  options: readonly ConfigOption[];
  unsaved: boolean;
}) {
  return (
    <Box
      data-run-config-agent-details
      sx={{
        "& [data-session-account]": {
          flexDirection: "row",
          flexWrap: "wrap",
          alignItems: "baseline",
          gap: uiSize(4),
          py: 0,
          "& > *": { mt: 0 },
          "& > .MuiDivider-root, & > .MuiTypography-root:nth-child(2)": { display: "none" },
          "&[data-session-account='default'] > .MuiTypography-root:nth-child(3)": {
            display: "none",
          },
          "& > .MuiTypography-body2": { fontSize: UI_TYPE.sm, fontWeight: UI_WEIGHT.medium },
          "& > .MuiTypography-caption": { fontSize: UI_TYPE.xs },
          "& > :not(.MuiTypography-root)": { flexBasis: "100%" },
        },
        "& .MuiAlert-root": {
          py: uiSize(2),
          px: uiSize(6),
          "& .MuiAlert-message": { py: uiSize(3), fontSize: UI_TYPE.xs },
          "& .MuiAlert-icon": {
            py: uiSize(3),
            "& .MuiSvgIcon-root": { fontSize: UI_ICON.sm, width: UI_ICON.sm, height: UI_ICON.sm },
          },
        },
        "& [data-config-revert] .MuiSvgIcon-root": {
          fontSize: UI_ICON.md,
          width: UI_ICON.md,
          height: UI_ICON.md,
        },
        "&:empty": { display: "none" },
      }}
    >
      {session && <SessionAccountDetails session={session} />}
      {!unsaved && <ConfigRevertBack sessionId={sessionId} options={options} />}
    </Box>
  );
}

function runConfigStart(
  focus: SessionSettingsFocus | "questions",
): "first" | "new_from" | "cache" | "questions" {
  return focus === "new_from" || focus === "cache" || focus === "questions" ? focus : "first";
}

function RunConfigurationDialogContent({
  onClose,
  sessionId,
  session,
  status,
  dead,
  options,
  optionPresentations,
  initialFocus,
}: RunConfigProps & { initialFocus: SessionSettingsFocus }): React.JSX.Element {
  const liveSession = useDesktopSessionById(sessionId) ?? session;
  const questions = useDesktopDelegatedQuestionCount(sessionId);
  const [startFocus] = useState<SessionSettingsFocus | "questions">(
    questions > 0 && initialFocus === "agent" ? "questions" : initialFocus,
  );
  const panelRef = useRef<HTMLDivElement>(null);
  const [activePane, setActivePane] = useState<"agent" | "tools" | "context">(
    startFocus === "new_from" || startFocus === "cache" || startFocus === "questions"
      ? "context"
      : "agent",
  );
  useRunConfigKeyboard(true, panelRef, runConfigStart(startFocus));
  const details = useRunConfigDetails(sessionId, liveSession);
  const [footerTarget, setFooterTarget] = useState<HTMLDivElement | null>(null);
  const disclosure = useRunConfigDisclosure(initialFocus, panelRef);
  const recommendedPresets = runConfigPresets(
    liveSession?.provider,
    options,
    liveSession?.provider_version,
    liveSession?.provider_generation_digest,
  );
  const draft = useRunConfigDraft(
    sessionId,
    options,
    true,
    onClose,
    panelRef,
    liveSession,
    optionPresentations,
  );
  const clockMs = useVisibleClockMs(30_000);
  const { currentData, loadedAtMs, liveActiveTurn } = draft.cacheMetrics;
  const cacheSummary = runConfigCacheSummary(
    currentData,
    loadedAtMs > 0 ? Math.max(0, clockMs - loadedAtMs) : 0,
    liveActiveTurn,
    draft.cache.rewriteCost,
  );
  return (
    <>
      <RunConfigurationDialogView
        open
        onClose={draft.closeConfig}
        dead={dead}
        status={status}
        options={options}
        draftOptions={optionsWithNotice(draft.draftOptions, liveSession?.next_mode_now)}
        optionHeld={(option) => heldOption(sessionId, liveSession, option) !== undefined}
        optionGate={(option, control) => (
          <OptionGate key={option.id} session={sessionId} option={option}>{control}</OptionGate>
        )}
        configDraft={draft.configDraft}
        optionPresentations={optionPresentations}
        cacheImpactContext={draft.cacheImpactContext}
        savedNames={draft.savedNames}
        recommendedPresets={recommendedPresets}
        unsaved={draft.unsaved}
        draftChangesCount={draft.draftChanges.length}
        discardArmed={draft.discardArmed}
        applying={draft.applying}
        applyError={draft.applyError}
        activePane={activePane}
        onActivePaneChange={setActivePane}
        panelRef={panelRef}
        onEditConfig={draft.editConfig}
        onApply={draft.requestApply}
        onDiscard={draft.discardConfig}
        {...details}
        serviceSession={sessionId}
        replaceDisabled={details.replaceDisabled || heldReason("session.fork", sessionId) !== undefined}
        cacheSummary={cacheSummary}
        cacheOpen={disclosure.cacheOpen}
        onToggleCache={disclosure.toggleCache}
        replaceOpen={disclosure.replaceOpen}
        contextFooter={<div ref={setFooterTarget} />}
        onReplace={liveSession ? disclosure.openReplace : undefined}
        agentHeader={
          <>
            <RunConfigAgentDetails
              session={liveSession}
              sessionId={sessionId}
              options={options}
              unsaved={draft.unsaved}
            />
            <HeldOptions session={liveSession} options={options} />
          </>
        }
        toolsContent={
          <Box data-run-config-tools sx={runConfigToolsSx}>
            <ServiceGate fn="session.tools" session={sessionId} block>
              <Tools sessionId={sessionId} heading={false} />
            </ServiceGate>
          </Box>
        }
        contextContent={
          <RunConfigContextBody
            disclosureRef={disclosure.disclosureRef}
            onDisclosureChange={disclosure.setReplaceOpen}
            footerTarget={footerTarget}
            sessionId={sessionId}
            liveSession={liveSession}
            cacheOpen={disclosure.cacheOpen}
            onPolicyChange={draft.refreshCache}
            onNavigateToDefaults={draft.closeConfig}
          />
        }
      />
      {draft.confirming && (
        <RunConfigCacheConfirm
          changes={draft.changes}
          cache={draft.cache}
          sessionLabel={liveSession?.title || sessionId}
          onApply={() => void draft.applyConfig()}
          onCancel={() => draft.setConfirming(false)}
          forkHeld={heldReason("session.forkTarget", sessionId)}
          onFork={draft.fork.available ? draft.fork.run : undefined}
        />
      )}
    </>
  );
}
