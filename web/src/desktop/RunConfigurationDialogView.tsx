import { ScrollEdges } from "@cowboy/app-shell";
import { Box } from "@mui/material";
import { type ReactNode, type RefObject, useState } from "react";
import { ENTER_LABEL, MOD_LABEL } from "../platform";
import type { ConfigOption, Status } from "../protocol";
import {
  providerConfigOptionDisabled,
  type ProviderConfigOptionPresentation,
} from "../providerConfigOptions";
import { type RunConfigDraft, runConfigPresets } from "../runConfigPresets";
import { uiSize } from "../ui/tokens/designTokens";
import type { DesktopShortcutGroup } from "./DesktopShortcutBar";
import type { CacheImpactContext } from "./cacheImpactPolicy";
import { isModalEditableTarget } from "./commands/modalGuard";
import { ConfigOptionControl, RecommendedPresetControls } from "./RunConfigControls";
import { RunConfigModal } from "./runConfig/RunConfigModal";
import {
  RunConfigPane,
  RunConfigPaneCaption,
  type RunConfigPaneId,
} from "./runConfig/RunConfigPane";
import { optionShortcut } from "./runConfigOptions";

// DOM order is pane order. The short panes stack in the left column; the
// Context pane fills the right column, widening when its fork form opens.
export const runConfigPanelSx = {
  flex: 1,
  minWidth: 0,
  minHeight: 0,
  display: "grid",
  gap: uiSize(8),
  p: uiSize(8),
  overflow: "auto",
  gridTemplateColumns: "minmax(0, 1fr)",
  gridTemplateAreas: '"agent" "tools" "context"',
  // On a narrow window scroll the stack, not three header-sized readers.
  gridTemplateRows: `minmax(${uiSize(320)}, max-content) minmax(${uiSize(240)}, max-content) minmax(${uiSize(360)}, 1fr)`,
  "@media (min-width: 980px)": {
    overflow: "hidden",
    gridTemplateColumns: "minmax(0, 1fr) minmax(0, 1fr)",
    // Keep the Tools reader useful even with six presets or large text.
    // A short Agent pane still takes just its content height.
    gridTemplateRows: `fit-content(58%) minmax(${uiSize(112)}, 1fr)`,
    gridTemplateAreas: '"agent context" "tools context"',
    "&:has([data-context-workbench='split'])": {
      gridTemplateColumns: "minmax(0, 0.8fr) minmax(0, 1.6fr)",
    },
  },
} as const;

function runConfigShortcutGroups({
  presets,
  direct,
  unsaved,
  discardArmed,
  canReplace,
  replaceShortcutActive,
}: {
  presets: number;
  direct: readonly string[];
  unsaved: boolean;
  discardArmed: boolean;
  canReplace: boolean;
  replaceShortcutActive: boolean;
}): DesktopShortcutGroup[] {
  return [
    {
      slots: [
        { shortcut: "[/]", label: "Pane" },
        { shortcut: "J/K", label: "Field" },
        { shortcut: "H/L", label: "Change" },
        { shortcut: "gg/G", label: "First · Last" },
        ...(presets > 0
          ? [
              {
                shortcut: presets > 1 ? `1–${Math.min(presets, 9)}` : "1",
                label: "Preset",
              },
            ]
          : []),
        ...(direct.length > 0 ? [{ shortcut: direct.join("/"), label: "Direct" }] : []),
        { shortcut: ENTER_LABEL, label: "Open · Toggle" },
        { shortcut: "␣", label: "Labels" },
        ...(canReplace
          ? [
              {
                shortcut: "R",
                label: "Replace / Fork",
                availability: replaceShortcutActive
                  ? ("available" as const)
                  : ("inactive" as const),
              },
            ]
          : []),
        {
          shortcut: `${MOD_LABEL}${ENTER_LABEL}`,
          label: "Apply",
          availability: unsaved ? "available" : "inactive",
        },
        ...(discardArmed ? [{ shortcut: "Esc", label: "Discard" }] : []),
      ],
    },
  ];
}

export interface RunConfigurationDialogViewProps {
  open: boolean;
  onClose: () => void;
  dead: boolean;
  status: Status;
  options: readonly ConfigOption[];
  draftOptions: readonly ConfigOption[];
  configDraft?: RunConfigDraft | undefined;
  optionPresentations: ReadonlyMap<string, ProviderConfigOptionPresentation>;
  cacheImpactContext?: CacheImpactContext | null | undefined;
  savedNames: ReadonlyMap<string, string>;
  recommendedPresets?: ReturnType<typeof runConfigPresets>;
  unsaved: boolean;
  draftChangesCount: number;
  discardArmed?: boolean;
  applying?: boolean;
  applyError?: string;
  activePane?: RunConfigPaneId;
  onActivePaneChange?: (pane: RunConfigPaneId) => void;
  panelRef?: RefObject<HTMLDivElement | null>;
  onEditConfig: (id: string, value: string | boolean) => void;
  /** Keeps an option in place and holds it while the service does not offer it. */
  optionHeld?: ((option: ConfigOption) => boolean) | undefined;
  optionGate?: ((option: ConfigOption, control: ReactNode) => ReactNode) | undefined;
  onApply: () => void;
  onDiscard: () => void;
  agentHeader?: ReactNode;
  toolsContent: ReactNode;
  contextContent: ReactNode;
  sessionTitle?: string | undefined;
  providerLabel?: string | undefined;
  accountLabel?: string | undefined;
  linkedCount?: number | undefined;
  cacheSummary?: string | undefined;
  cacheOpen?: boolean | undefined;
  onToggleCache?: (() => void) | undefined;
  contextFooter?: ReactNode;
  replaceOpen?: boolean | undefined;
  onReplace?: (() => void) | undefined;
  replaceDisabled?: boolean | undefined;
  forkOnly?: boolean | undefined;
  serviceSession?: string | undefined;
}

function focusedRunConfigPane(target: EventTarget): RunConfigPaneId | undefined {
  const pane =
    target instanceof Element
      ? target.closest<HTMLElement>("[data-config-pane]")?.dataset.configPane
      : undefined;
  return pane === "agent" || pane === "tools" || pane === "context" ? pane : undefined;
}

function RunConfigAgentPane({
  props,
  active,
}: {
  props: RunConfigurationDialogViewProps;
  active: boolean;
}) {
  const {
    status,
    draftOptions,
    configDraft,
    optionPresentations,
    cacheImpactContext,
    savedNames,
    recommendedPresets = [],
    applying = false,
    agentHeader,
    onEditConfig,
    optionGate = (_option, control) => control,
    optionHeld = () => false,
  } = props;
  return (
    <RunConfigPane
      pane="agent"
      active={active}
      title="1 · AGENT"
      caption={
        <RunConfigPaneCaption
          before="Staged until Apply · model first"
          after="rebuilds the prompt cache"
        />
      }
    >
      {agentHeader}
      {recommendedPresets.length > 0 && (
        <RecommendedPresetControls
          presets={recommendedPresets}
          options={draftOptions}
          draft={configDraft}
          onChange={onEditConfig}
        />
      )}
      {draftOptions.map((option) => optionGate(option, (
        <ConfigOptionControl
          key={option.id}
          option={option}
          presentation={optionPresentations.get(option.id)}
          cacheImpactContext={cacheImpactContext}
          savedName={savedNames.get(option.id)}
          onChange={onEditConfig}
          disabled={
            applying || optionHeld(option) || providerConfigOptionDisabled(status, optionPresentations.get(option.id))
          }
        />
      )))}
    </RunConfigPane>
  );
}

/** Pure 3-pane Desktop Run Configuration workbench (Agent · Tools · Context). */
export function RunConfigurationDialogView(
  props: RunConfigurationDialogViewProps,
): React.JSX.Element | null {
  const {
    open,
    onClose,
    dead,
    options,
    recommendedPresets = [],
    unsaved,
    draftChangesCount,
    discardArmed = false,
    applying = false,
    applyError = "",
    activePane: controlledPane,
    onActivePaneChange,
    panelRef,
    onApply,
    onDiscard,
    toolsContent,
    contextContent,
    sessionTitle,
    providerLabel,
    accountLabel,
    linkedCount,
    cacheSummary,
    cacheOpen,
    onToggleCache,
    onReplace,
    replaceOpen, contextFooter,
    replaceDisabled = false,
    forkOnly = false,
    serviceSession,
  } = props;
  const [internalPane, setInternalPane] = useState<RunConfigPaneId>("agent");
  const [replaceShortcutActive, setReplaceShortcutActive] = useState(true);
  const activePane = controlledPane ?? internalPane;
  const setActivePane = onActivePaneChange ?? setInternalPane;
  const directConfigShortcuts = options
    .map(optionShortcut)
    .filter((shortcut): shortcut is string => shortcut !== undefined);
  if (!open) return null;
  return (
    <RunConfigModal
      open
      onClose={onClose}
      title="Run configuration"
      fill
      panelRef={panelRef}
      onFocusTarget={(target) => {
        const pane = focusedRunConfigPane(target);
        if (pane) setActivePane(pane);
        setReplaceShortcutActive(
          !isModalEditableTarget(target) &&
            !(target instanceof Element && target.closest("[data-run-config-questions]")),
        );
      }}
      asleep={dead}
      sessionTitle={sessionTitle}
      providerLabel={providerLabel}
      accountLabel={accountLabel}
      cacheSummary={cacheSummary}
      cacheOpen={cacheOpen}
      onToggleCache={onToggleCache}
      onReplace={onReplace}
      replaceOpen={replaceOpen}
      replaceDisabled={replaceDisabled}
      replaceShortcutActive={replaceShortcutActive}
      forkOnly={forkOnly}
      serviceSession={serviceSession}
      shortcutGroups={runConfigShortcutGroups({
        presets: recommendedPresets.length,
        direct: directConfigShortcuts,
        unsaved,
        discardArmed,
        canReplace: !!onReplace && !replaceDisabled,
        replaceShortcutActive,
      })}
      apply={
        unsaved || applyError
          ? {
              count: draftChangesCount,
              applying,
              discardArmed,
              error: applyError,
              onApply,
              onDiscard,
            }
          : undefined
      }
    >
      <Box data-run-config-grid sx={runConfigPanelSx}>
        <RunConfigAgentPane props={props} active={activePane === "agent"} />
        <RunConfigPane
          pane="tools"
          active={activePane === "tools"}
          title="2 · TOOLS"
          caption={
            <RunConfigPaneCaption
              before="Saves as you change"
              after="tools may rebuild the cache"
            />
          }
        >
          {toolsContent}
        </RunConfigPane>
        <RunConfigPane
          pane="context"
          active={activePane === "context"}
          title="3 · CONTEXT"
          caption={
            <RunConfigPaneCaption
              before={`${linkedCount ?? "…"} linked`}
              after="linking rebuilds the cache"
            />
          }
          footer={contextFooter}
        >
          {contextContent}
        </RunConfigPane>
        <ScrollEdges />
      </Box>
    </RunConfigModal>
  );
}
