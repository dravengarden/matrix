import { flushSync } from "react-dom";
import { requestSessionRename } from "./rename/renameTargets";
import { useSurfaceProfile } from "./surface/SurfaceProfile";
import { desktopSize } from "./surface/desktopSize";
import { useCallback, useEffect, useId, useMemo, useState } from "react";
import { Box, ButtonBase, CircularProgress, Collapse, Divider, IconButton, Stack, Typography, useMediaQuery } from "@mui/material";
import { Close, ExpandMore } from "@mui/icons-material";
import { type SessionAction } from "./agentCommands";
import { SessionReloadDialog } from "./SessionReloadDialog";
import { ProviderUpdateDialog } from "./ProviderUpdateDialog";
import { Kbd } from "./Kbd";
import type { SessionActionOwner } from "./sessionActionWait";
import { providerName } from "./providerPresentation";
import { type TranscriptProjection } from "./explore/exploreStore";
import { haptic } from "./haptic";
import { useNetworkActionState } from "./NetworkActionFeedback";
import type { ConfigOptionChange } from "./configOptionMutation";
import { providerConfigOptionDisabled, providerConfigOptionPresentations } from "./providerConfigOptions";
import { activeRunConfigPreset, runConfigCurrentTitle, runConfigPresetChanges, runConfigPresets, runConfigSummary } from "./runConfigPresets";
import type { ConfigOption, SessionMeta, Status } from "./protocol";
import { heldOption, HeldOptions, OptionGate, optionsWithNotice } from "./service/OptionGate";
import { Sheet } from "./Sheet";
import { MobileSheetDismiss } from "@cowboy/app-shell";
import { type SessionSettingsFocus } from "./sessionSettingsOpen";
import { ConfigRevertBack } from "./ConfigRevertBack";

export {
  ConfigSheetDropdown,
  MONO,
  RecommendedRunConfigPresetButton,
  SessionActionConfirmDialog,
  SheetDetailRow,
  WorkspaceOptionsSection,
} from "./composerSheet/ComposerSheetControls";
export {
  compactCacheDuration,
  compactCacheTokens,
  SessionInfoSection,
} from "./composerSheet/SessionInfoSection";
export {
  ServiceSessionProviderSection,
  SessionProviderSection,
  SessionProviderUsage,
} from "./composerSheet/SessionProviderSections";
import {
  ConfigSheetDropdown,
  RecommendedRunConfigPresetButton,
  SessionActionConfirmDialog,
  WorkspaceOptionsSection,
} from "./composerSheet/ComposerSheetControls";
import { SessionInfoSection } from "./composerSheet/SessionInfoSection";
import { SessionBehaviorSections } from "./composerSheet/SessionBehaviorSections";
import { SessionProviderSection } from "./composerSheet/SessionProviderSections";

function useComposerSheetFocus(
  open: boolean,
  focus: SessionSettingsFocus,
  sessionId: string | undefined,
): void {
  useEffect(() => {
    if (!open || (focus !== "agent" && focus !== "cache")) return undefined;
    const selector = focus === "cache"
      ? "[data-prompt-cache-card]"
      : "[data-session-settings-agent]";
    const frame = globalThis.requestAnimationFrame(() => {
      document.querySelector<HTMLElement>(selector)
        ?.scrollIntoView({ block: "start", behavior: "smooth" });
    });
    return () => globalThis.cancelAnimationFrame(frame);
  }, [focus, open, sessionId]);
}

export function ComposerSheet({
  open,
  focus = "session",
  onClose,
  session,
  options,
  loading,
  status,
  compacting,
  compactAction,
  clearAction,
  onSessionAction,
  projection,
  onProjectionChange,
  onApplyPreset,
  onSelectOption,
}: {
  open: boolean;
  focus?: SessionSettingsFocus;
  onClose: () => void;
  session: SessionMeta | undefined;
  options: ConfigOption[];
  loading: boolean;
  status: Status;
  compacting: boolean;
  compactAction: SessionAction | null;
  clearAction: SessionAction | null;
  onSessionAction: (action: SessionAction, owner?: SessionActionOwner) => Promise<void>;
  projection?: TranscriptProjection | undefined;
  onProjectionChange?: ((projection: TranscriptProjection) => void) | undefined;
  onApplyPreset: (changes: readonly ConfigOptionChange[]) => Promise<void>;
  onSelectOption: (configId: string, value: string | boolean) => boolean;
}): React.JSX.Element {
  // Phones and portrait touch tablets keep the bottom sheet. Pointer-driven
  // devices from 768px and every viewport >=1024px get a centered dialog.
  const useSheetSurface = useMediaQuery(
    "(max-width: 767.95px), (min-width: 768px) and (max-width: 1023.95px) and (pointer: coarse)",
  );
  const recommendedPresets = runConfigPresets(
    session?.provider,
    options,
    session?.provider_version,
    session?.provider_generation_digest,
  );
  const optionPresentations = useMemo(
    () =>
      providerConfigOptionPresentations(
        session?.provider,
        session?.provider_version,
        session?.provider_generation_digest,
      ),
    [
      session?.provider,
      session?.provider_generation_digest,
      session?.provider_version,
    ],
  );
  const authoritativeActivePreset = activeRunConfigPreset(
    recommendedPresets,
    options,
  );
  const [pendingPresetId, setPendingPresetId] = useState<string | null>(null);
  const presetAction = useNetworkActionState();
  const pendingPreset = pendingPresetId === null
    ? undefined
    : recommendedPresets.find((preset) => preset.id === pendingPresetId);
  const currentConfigSummary = runConfigSummary(options);
  const currentConfigTitle = runConfigCurrentTitle(
    authoritativeActivePreset?.name,
  );
  const [customizeAgent, setCustomizeAgent] = useState(false);
  const agentDetailsId = useId();
  const [sessionActionsExpanded, setSessionActionsExpanded] = useState(false);
  const [workspaceOptionsExpanded, setWorkspaceOptionsExpanded] = useState(
    false,
  );
  const [cmdConfirm, setCmdConfirm] = useState<SessionAction | null>(null);
  const [reloadConfirm, setReloadConfirm] = useState(false);
  const [updateConfirm, setUpdateConfirm] = useState(false);
  const closeUpdateConfirm = useCallback(() => setUpdateConfirm(false), []);
  useEffect(() => {
    if (open) {
      setUpdateConfirm(false);
      setCustomizeAgent(false);
      setPendingPresetId(null);
      setSessionActionsExpanded(false);
      setWorkspaceOptionsExpanded(false);
      setCmdConfirm(null);
      setReloadConfirm(false);
    }
  }, [open, session?.id]);
  useComposerSheetFocus(open, focus, session?.id);
  const showAgentDetails = recommendedPresets.length === 0 || customizeAgent;
  const desktop = useSurfaceProfile().kind === "desktop";
  const renameTitle = (anchor: HTMLElement) => {
    if (!session) return;
    if (desktop) requestSessionRename(session, "title", anchor);
    else flushSync(() => {
      onClose();
      requestSessionRename(session, "title");
    });
  };
  const close = (): void => {
    setSessionActionsExpanded(false);
    setWorkspaceOptionsExpanded(false);
    setCmdConfirm(null);
    onClose();
  };
  const confirmSessionAction = async (owner?: SessionActionOwner): Promise<void> => {
    if (cmdConfirm === null) return;
    const action = cmdConfirm;
    if (action.kind !== "reset") setCmdConfirm(null);
    try { await onSessionAction(action, owner); }
    finally { if (action.kind === "reset") setCmdConfirm((current) => current === action ? null : current); }
  };
  return (
    <>
      <Sheet
      open={open}
      onClose={close}
      forceSheet={useSheetSurface}
      cover={useSheetSurface}
      wide
      mobileDismiss={useSheetSurface ? "none" : "header"}
      floatingActions
      actions={useSheetSurface ? <MobileSheetDismiss onClose={close} /> : undefined}
      title={useSheetSurface ? undefined : (
        <Stack
          direction="row"
          alignItems="center"
          justifyContent="space-between"
        >
          <Typography variant="h6" component="span" sx={{ fontWeight: 700 }}>
            Session settings
          </Typography>
          <Box sx={{ position: "relative", display: "inline-flex" }}>
            <IconButton
              aria-label="close session settings"
              onClick={close}
              size="small"
            >
              <Close fontSize="small" />
            </IconButton>
            <Kbd keys="Esc" floating />
          </Box>
        </Stack>
      )}
    >
      <HeldOptions session={session} options={options} />
      {(loading || options.length > 0) && (
        <>
          <Box data-session-settings-agent sx={{ py: 1.5 }}>
            <Typography
              variant="overline"
              color="text.secondary"
              sx={{ letterSpacing: 0.8, lineHeight: 1.6 }}
            >
              Agent
            </Typography>
            {status === "exited" && (
              <Typography variant="body2" color="text.secondary" sx={{ mt: 0.5 }}>
                Changes are saved for your next message. The session stays asleep.
              </Typography>
            )}
            {session && <ConfigRevertBack sessionId={session.id} options={options} />}
            {loading
              ? (
                <Stack
                  direction="row"
                  spacing={1.5}
                  alignItems="center"
                  sx={{ py: 1, color: "text.secondary" }}
                >
                  <CircularProgress size={desktopSize(16)} />
                  <Typography variant="body2">
                    Loading agent options…
                  </Typography>
                </Stack>
              )
              : (
                // Selecting a value does NOT close the sheet — mode, model, and
                // effort are commonly changed together, and each <Select> already
                // closes its own menu on pick. The user dismisses the sheet by
                // tapping outside once they're done.
                <Stack spacing={1.25} sx={{ mt: 1.25 }}>
                  {recommendedPresets.length > 0
                    ? (
                      <ButtonBase
                        aria-label={showAgentDetails
                          ? "Collapse current agent configuration"
                          : "Expand current agent configuration"}
                        aria-expanded={showAgentDetails}
                        aria-controls={agentDetailsId}
                        onClick={(): void => {
                          haptic();
                          setCustomizeAgent((value) => !value);
                        }}
                        sx={{
                          width: "100%",
                          minHeight: 44,
                          px: 0.5,
                          borderRadius: 1.5,
                          justifyContent: "space-between",
                          color: "text.secondary",
                          textAlign: "left",
                          "&:active": { bgcolor: "action.hover" },
                        }}
                      >
                        <Box sx={{ minWidth: 0, pr: 1 }}>
                          <Typography
                            variant="body2"
                            sx={{ fontWeight: 650 }}
                          >
                            {currentConfigTitle}
                          </Typography>
                          <Typography
                            variant="caption"
                            color="text.secondary"
                            sx={{ display: "block", lineHeight: 1.35 }}
                          >
                            {pendingPreset
                              ? `Applying ${pendingPreset.name}…`
                              : currentConfigSummary}
                          </Typography>
                        </Box>
                        <ExpandMore
                          fontSize="small"
                          sx={{
                            flexShrink: 0,
                            transform: showAgentDetails
                              ? "rotate(180deg)"
                              : "none",
                            transition: (theme) =>
                              theme.transitions.create("transform"),
                          }}
                        />
                      </ButtonBase>
                    )
                    : (
                      <Box>
                        <Typography
                          variant="body2"
                          sx={{ fontWeight: 650 }}
                        >
                          {currentConfigTitle}
                        </Typography>
                        <Typography
                          variant="caption"
                          color="text.secondary"
                          sx={{ display: "block", lineHeight: 1.35 }}
                        >
                          {pendingPreset
                            ? `Applying ${pendingPreset.name}…`
                            : currentConfigSummary}
                        </Typography>
                      </Box>
                    )}
                  <Collapse
                    in={showAgentDetails}
                    id={agentDetailsId}
                    unmountOnExit={recommendedPresets.length > 0}
                  >
                    <Stack
                      spacing={2}
                      sx={{ pt: recommendedPresets.length > 0 ? 0.5 : 0 }}
                    >
                      {optionsWithNotice(options, session?.next_mode_now).map((opt) => (
                        <OptionGate key={opt.id} session={session?.id ?? ""} option={opt}>
                        <ConfigSheetDropdown
                          option={opt}
                          disabled={heldOption(session?.id ?? "", session, opt) !== undefined ||
                            providerConfigOptionDisabled(
                              status,
                              optionPresentations.get(opt.id),
                            )}
                          onSelect={(value): void => {
                            onSelectOption(opt.id, value);
                          }}
                        />
                        </OptionGate>
                      ))}
                    </Stack>
                  </Collapse>
                  {recommendedPresets.length > 0 && (
                    <>
                      <Typography
                        variant="caption"
                        color="text.secondary"
                        sx={{ fontWeight: 700 }}
                      >
                        Recommended
                      </Typography>
                      <Box
                        sx={{
                          display: "grid",
                          gridTemplateColumns: {
                            xs: "1fr",
                            sm: "repeat(2, minmax(0, 1fr))",
                          },
                          gap: 1,
                        }}
                      >
                        {recommendedPresets.map((preset) => (
                          <RecommendedRunConfigPresetButton
                            key={preset.id}
                            preset={preset}
                            selected={authoritativeActivePreset?.id ===
                              preset.id}
                            disabled={presetAction.pending}
                            pending={pendingPresetId === preset.id}
                            progress={pendingPresetId === preset.id &&
                              presetAction.progress}
                            onActivate={(): void => {
                              const changes = runConfigPresetChanges(
                                preset,
                                options,
                              );
                              if (changes.length === 0) {
                                setPendingPresetId(null);
                                setCustomizeAgent(false);
                                return;
                              }
                              setPendingPresetId(preset.id);
                              haptic();
                              void presetAction.run(() =>
                                onApplyPreset(changes)
                              ).then((succeeded) => {
                                setPendingPresetId(null);
                                if (succeeded) setCustomizeAgent(false);
                              });
                            }}
                          />
                        ))}
                      </Box>
                    </>
                  )}
                </Stack>
              )}
          </Box>
        </>
      )}
      {session && <SessionBehaviorSections session={session} />}
      {session && (
        <>
          <Divider />
          <SessionInfoSection
            session={session}
            onRenameTitle={renameTitle}
            compactAction={compactAction}
            clearAction={clearAction}
            compacting={compacting}
            actionsExpanded={sessionActionsExpanded}
            onActionsExpandedChange={setSessionActionsExpanded}
            onSessionAction={setCmdConfirm}
            onReload={(): void => setReloadConfirm(true)}
            onProviderUpdate={(): void => setUpdateConfirm(true)}
            onNavigateToDefaults={onClose}
          />
          <WorkspaceOptionsSection
            session={session}
            expanded={workspaceOptionsExpanded}
            onExpandedChange={setWorkspaceOptionsExpanded}
            projection={projection}
            onProjectionChange={onProjectionChange}
          />
          <SessionProviderSection session={session} />
        </>
      )}
      <SessionActionConfirmDialog
        action={cmdConfirm} sessionId={session?.id}
        provider={providerName(
          session?.provider ?? "",
          session?.provider_version,
          session?.provider_generation_digest,
        )}
        activeTurn={session?.status === "busy" ||
          session?.status === "starting"}
        onClose={(): void => setCmdConfirm(null)}
        onConfirm={confirmSessionAction}
      />
      <SessionReloadDialog
        session={open && reloadConfirm ? session : null}
        onClose={(): void => setReloadConfirm(false)}
      />
      <ProviderUpdateDialog
        session={open && updateConfirm ? session : null}
        onClose={closeUpdateConfirm}
      />
      </Sheet>
    </>
  );
}

// Read-only session metadata at the top of the options sheet. This used to
// live behind a long-press on the mobile title bar (a gesture nobody found),
// so it now rides the one popup the user already opens to change mode / model
// / effort. Desktop shows the same facts in the persistent sidebar, so this
// section only renders inside the compact-tier sheet.
export interface DeepseekCacheProtectionStatus {
  state: "protected" | "inactive" | "disabled";
  protected_tokens?: number;
  last_verified_at_ms?: number;
  next_attempt_at_ms?: number;
  scheduled_interval_ms?: number;
  base_interval_ms?: number;
  adaptive_interval_ms?: number;
  minimum_interval_ms?: number;
  maximum_interval_ms?: number;
  jitter_ms?: number;
  expires_at_ms?: number;
  attempts?: number;
  maximum_attempts?: number;
  maximum_age_ms?: number;
  configuredEnabled?: boolean;
  optionId?: string;
  appliedEnabled?: boolean;
  minimumHitTokens?: number;
  contextUsed?: number;
}
