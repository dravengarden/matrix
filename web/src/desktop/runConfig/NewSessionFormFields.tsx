import { AgentFields } from "../../agents/AgentPicker";
import type { useAgentChoice } from "../../agents/useAgents";
import { useRef } from "react";

import { Alert, Box, Button } from "@mui/material";
import { ExpandMore } from "@mui/icons-material";
import { Action, Notice } from "../../ui";
import { AiInstallationPicker } from "../../AiInstallationPicker";
import { WorkspacePicker } from "../../WorkspacePicker";
import { ForkOutcome } from "../../ForkOutcome";
import { ForkPointPicker, type useSessionForkPoints } from "../../ForkPointPicker";
import {
  ForkConfiguration,
  type useForkTargetOptions,
  type resolveForkOverrides,
  type useScopedForkOverrides,
} from "../../ForkConfiguration";
import { SessionSubscription, subscriptionChoices, type useSessionSubscription } from "../../SessionSubscription";
import type { useProjectPlacement } from "../../useProjectPlacement";
import type { installationPresetsForAccount, useTargetPreset } from "../../newSessionPreset";
import { ServiceGate } from "../../service/ServiceGate";
import { ContextField } from "./ContextField";
/** Bring the project field into reach: Desktop shows it, touch discloses it. */
export function ContextNotice({
  compact,
  tone,
  children,
  action,
}: {
  compact: boolean;
  tone: "error" | "warning";
  children: React.ReactNode;
  action?: React.ReactNode;
}) {
  return compact ? (
    <Notice compact tone={tone} action={action}>
      {children}
    </Notice>
  ) : (
    <Alert severity={tone} action={action}>
      {children}
    </Alert>
  );
}

function chooseProject(desktop: boolean, disclose: (open: boolean) => void): void {
  if (!desktop) return disclose(true);
  const field = document.querySelector<HTMLElement>(
    "[data-fork-project] [role='combobox'], [data-fork-project] input",
  );
  field?.scrollIntoView({ block: "nearest" });
  field?.focus();
}

/** Desktop: the installation and subscription side by side. */
const targetGridSx = {
  display: "grid",
  gridTemplateColumns: "repeat(auto-fit, minmax(220px, 1fr))",
  gap: 1.25,
};

export interface NewSessionFormFieldsProps {
  choice: ReturnType<typeof useAgentChoice>;
  /** The source whose agent, project and settings a fork takes over unchanged. */
  keptBy: string | undefined;
  compact: boolean;
  desktop: boolean;
  placement: ReturnType<typeof useProjectPlacement>;
  provider: string;
  subscription: ReturnType<typeof useSessionSubscription>;
  busy: boolean;
  locked: boolean;
  allowFork: boolean;
  samePlacement: boolean;
  forkPoints: ReturnType<typeof useSessionForkPoints>;
  selectedTurn: ReturnType<typeof useSessionForkPoints>["selectedTurn"];
  sourceBusy: boolean;
  forkOnly: boolean;
  sameAccount: boolean;
  copiesWorktree: boolean;
  supportsWorkspaceMode: boolean;
  forkMode: "fork" | "linked";
  waitForTurn: boolean;
  queued: number;
  copyUncommitted: boolean;
  setCopyUncommitted: (value: boolean) => void;
  advanced: boolean;
  setAdvanced: (value: boolean) => void;
  presets: ReturnType<typeof installationPresetsForAccount>;
  preset: ReturnType<typeof useTargetPreset>[0];
  setPreset: ReturnType<typeof useTargetPreset>[1];
  inheritSettings: boolean;
  setInheritSettings: (value: boolean) => void;
  target: ReturnType<typeof useForkTargetOptions>;
  overrideState: ReturnType<typeof resolveForkOverrides>;
  setOverrides: ReturnType<typeof useScopedForkOverrides>[1];
  savedInherit: boolean;
  sourceProvider: string;
}
/** Shows what the copy keeps, in the usual place and out of use. */
function Kept({ by, children }: { by: string | undefined; children: React.ReactNode }) {
  return (
    <ServiceGate fn={by ? "session.forkTarget" : undefined} session={by} block>
      {children}
    </ServiceGate>
  );
}
export function NewSessionFormFields(props: NewSessionFormFieldsProps) {
  const {
    compact,
    desktop,
    placement,
    provider,
    locked,
    allowFork,
    samePlacement,
    selectedTurn,
    sourceBusy,
    forkOnly,
    sameAccount,
    copiesWorktree,
    supportsWorkspaceMode,
    forkMode,
    waitForTurn,
    queued,
    copyUncommitted,
    setCopyUncommitted,
    advanced,
    setAdvanced,
    presets,
    preset,
    setPreset,
    inheritSettings,
    setInheritSettings,
    target,
    overrideState,
    setOverrides,
    savedInherit,
    sourceProvider,
  } = props;
  const project = (
    <WorkspacePicker
      label="Project"
      entries={placement.projects}
      value={placement.project?.value || ""}
      onChange={placement.selectProject}
    />
  );
  const outcome = (
    <ForkOutcome
      compact={compact}
      forkOnly={forkOnly}
      allowFork={allowFork}
      sameAccount={sameAccount}
      samePlacement={samePlacement}
      copiesWorktree={copiesWorktree}
      supportsWorkspaceMode={supportsWorkspaceMode}
      forkMode={forkMode}
      waitForTurn={waitForTurn && queued === 0}
      sourceBusy={sourceBusy}
      copyUncommitted={copyUncommitted}
      onCopyUncommitted={setCopyUncommitted}
      forkPointLabel={selectedTurn ? `Turn ${String(selectedTurn.turnNumber)}` : undefined}
    />
  );
  return (
    <>
      <TargetFields {...props} />
      {!compact && outcome}
      {!placement.loading && !placement.error && !placement.project && !props.keptBy && (
        <ContextNotice
          compact={compact}
          tone="warning"
          action={
            compact ? (
              <Action variant="ghost" onClick={() => chooseProject(desktop, setAdvanced)}>
                Choose project
              </Action>
            ) : (
              <Button onClick={() => chooseProject(desktop, setAdvanced)}>Choose project</Button>
            )
          }
        >
          {desktop ? "Choose a project below first." : "Choose a project in More options first."}
        </ContextNotice>
      )}
      <Kept by={props.keptBy}><ForkConfiguration
        agentMode={!props.choice.legacy}
        disclosure={
          <Button
            size="small"
            endIcon={<ExpandMore sx={{ transform: advanced ? "rotate(180deg)" : undefined }} />}
            aria-expanded={advanced}
            onClick={() => setAdvanced(!advanced)}
            sx={{ alignSelf: "flex-start", px: 0, textTransform: "none" }}
          >
            {advanced ? "Fewer options" : "More options"}
          </Button>
        }
        compact={compact}
        savedInherit={savedInherit}
        provider={provider}
        presets={presets}
        preset={preset}
        onPreset={setPreset}
        inherit={inheritSettings}
        onInherit={setInheritSettings}
        sameProvider={provider === sourceProvider}
        options={target.options}
        loading={target.loading}
        optionsError={target.error}
        overrides={overrideState.display}
        onOverrides={setOverrides}
        advanced={advanced}
        locked={locked}
        project={compact ? null : project}
      /></Kept>
      {compact && outcome}
    </>
  );
}

function TargetFields({
  choice,
  keptBy,
  compact,
  desktop,
  placement,
  provider,
  subscription,
  busy,
  locked,
  allowFork,
  samePlacement,
  forkPoints,
  selectedTurn,
  sourceBusy,
  setPreset,
}: NewSessionFormFieldsProps) {
  const selectInstallation = (value: string) => {
    if (placement.installations.find((item) => item.value === value)?.provider !== provider) setPreset(undefined);
    placement.selectInstallation(value);
  };
  const initial = useRef<Record<string, string>>({});
  const field = (
    label: string,
    shortcut: string,
    children: React.ReactNode,
    detail?: string,
    current?: string,
    onStep?: (delta: -1 | 1) => void,
  ) => {
    if (current && initial.current[label] === undefined) initial.current[label] = current;
    const savedName =
      current && initial.current[label] !== current ? initial.current[label] : undefined;
    return compact ? (
      <ContextField label={label} shortcut={shortcut} detail={detail} savedName={savedName} onStep={keptBy && label !== "Fork from" ? undefined : onStep}>
        {children}
      </ContextField>
    ) : (
      children
    );
  };
  const project = (
    <Box data-fork-project>
      <WorkspacePicker
        label="Project"
        entries={placement.projects}
        value={placement.project?.value || ""}
        onChange={placement.selectProject}
        cockpit={compact}
        compact={compact}
      />
    </Box>
  );
  return (
    <>
      {placement.error && !choice.legacy && !keptBy && <ContextNotice compact={compact} tone="warning">{placement.error}</ContextNotice>}
      <Kept by={keptBy}><AgentFields choice={choice} placement={placement} disabled={locked} unavailable={Boolean(placement.project && !placement.loading && !placement.ready)}>
      <Box
        data-new-session-target
        sx={desktop && !compact ? targetGridSx : { display: "contents" }}
      >
        {field(
          "Installation",
          "I",
          <AiInstallationPicker
            cockpit={compact}
            compact={compact}
            installations={placement.installations}
            value={placement.installation?.value || ""}
            onChange={selectInstallation}
            helperText={
              placement.error || (placement.loading ? "Checking available installations…" : "")
            }
          />,
          placement.error || placement.installation?.label,
          placement.installation?.label,
          (delta) => stepChoice(placement.installations.filter((item) => !item.full).map((item) => item.value), placement.installation?.value, delta, selectInstallation),
        )}
        {field(
          "Subscription",
          "S",
          <SessionSubscription
            cockpit={compact}
            compact={compact}
            state={subscription}
            disabled={busy}
            desktop={desktop}
            helperText=""
          />,
          undefined,
          subscription.data?.registry.accounts.find((account) => account.id === subscription.value)
            ?.label ?? subscription.value,
          (delta) => stepChoice(subscriptionChoices(subscription.data, provider, subscription.loginReason).filter((item) => !item.reason).map((item) => item.id), subscription.value, delta, subscription.select),
        )}
      </Box>
      </AgentFields></Kept>
      {compact && <Kept by={keptBy}>{field("Project", "W", project, placement.project?.help, placement.project?.label, (delta) => stepChoice(placement.projects.filter((item) => !item.hidden || item.value === placement.project?.value).map((item) => item.value), placement.project?.value, delta, placement.selectProject))}</Kept>}
      {allowFork &&
        samePlacement &&
        field(
          "Fork from",
          "T",
          <ForkPointPicker
            compact={compact}
            turns={forkPoints.turns}
            selectedKey={forkPoints.selectedKey}
            selectedTurn={selectedTurn}
            sourceBusy={sourceBusy}
            disabled={locked}
            desktop={desktop}
            onChange={forkPoints.selectKey}
          />,
          undefined,
          selectedTurn ? `Turn ${selectedTurn.turnNumber}` : "Whole conversation (latest)",
          (delta) => stepChoice(["latest", ...[...forkPoints.turns].reverse().map((turn) => turn.itemKey)], forkPoints.selectedKey, delta, forkPoints.selectKey),
        )}
    </>
  );
}

function stepChoice(values: readonly string[], current: string | undefined, delta: -1 | 1, select: (value: string) => void) {
  const index = values.indexOf(current ?? "");
  const next = values[Math.max(0, Math.min(values.length - 1, Math.max(0, index) + delta))];
  if (next !== undefined && next !== current) select(next);
}
