import { agentProvider, useAgentChoice } from "./agents/useAgents";
import { ServiceGate } from "./service/ServiceGate";
import { heldReason } from "./service/serviceFunctions";
import { Action, ChromeAction, Text, uiSize } from "./ui";
import { ArrowBack } from "@mui/icons-material";
import { ContextNotice } from "./desktop/runConfig/NewSessionFormFields";
import { NewSessionFormLayout } from "./desktop/runConfig/NewSessionFormLayout";
import { memo, useEffect, useRef, useState } from "react";
import { Box, Button, Stack, type SxProps, type Theme, Typography } from "@mui/material";
import { ExpandMore, ForkRightOutlined } from "@mui/icons-material";
import { isManagedChild } from "./managedCalls";
import type { SessionMeta } from "./protocol";
import { useSessionContextSettingsStore } from "./useSessionContextSettingsStore";
import { sessionExecution } from "./sessionExecution";
import { SessionContextPicker } from "./SessionContextPicker";
import {
  openContextDestination,
  saveSessionContext,
  type SessionContext,
  pendingSources,
  trackLinkEdit,
  useSessionContext,
  withoutAgentSwitch,
} from "./sessionContext";
import { useCardAccess } from "./useCardAccess";
import { useCreationPlacement } from "./agents/useCreationPlacement";
import { useProjectPlacement } from "./useProjectPlacement";
import {
  resolveForkOverrides,
  useForkTargetOptions,
  useScopedForkOverrides,
} from "./ForkConfiguration";
import { NewSessionActions } from "./NewSessionActions";
import { buildNewSessionActionFeedback } from "./newSessionActionFeedback";
import { useSwitchSubscription } from "./SessionSubscription";
import { useSurfaceProfile } from "./surface/SurfaceProfile";
import { ConfirmSheet } from "./Sheet";
import { SessionProvenance } from "./SessionContextCue";
import { useHistorySession } from "./sessionHistory";
import { useSubscriptionAccounts } from "./subscriptionAccounts";
import { accountIdentity } from "./accountIdentity";
import { useNewFromDisclosure, useSessionForkPoints, useSettingsForkPlan } from "./ForkPointPicker";
import {
  closeSessionSettings,
  type ForkPointSelection,
  requestComposerFocus,
} from "./sessionSettingsOpen";
import { installationPresetsForAccount, useTargetPreset } from "./newSessionPreset";

/** Three questions, one place each. How this agent runs lives in the Agent
 *  block above. Here: what the next message can read (Link sessions), and
 *  where the work goes (Replace or fork). */
export function SessionContextSettings({
  session,
  provenance = true,
  allowFork = true,
  inlineLinks = false,
  disclosureRef,
  onDisclosureChange,
  footerTarget,
}: {
  session: SessionMeta;
  provenance?: boolean;
  /** An empty session has no conversation to branch. */
  allowFork?: boolean;
  /** Desktop workbench: Replace or fork first, then the session tree in
   *  place, filling the rest of the pane. */
  inlineLinks?: boolean;
  disclosureRef?: React.RefObject<(() => void) | null>;
  onDisclosureChange?: (open: boolean) => void;
  footerTarget?: HTMLElement | null | undefined;
}): React.JSX.Element {
  const [draft, setDraft] = useState<string[] | null>(null);
  // Remounting the form takes a fresh snapshot of the context it replaces.
  const [formGeneration, setFormGeneration] = useState(0);
  const actions = useRef<HTMLDivElement>(null);
  const { data, error, reload } = useSessionContext(session.id);
  const handedOff = useHistorySession(session.id);
  const { open, setOpen, requestedForkPoint, toggleOpen } = useNewFromDisclosure(
    session.id,
    Boolean(data),
    inlineLinks,
    actions,
    reload,
  );
  if (disclosureRef) disclosureRef.current = toggleOpen;
  useEffect(() => {
    onDisclosureChange?.(open);
  }, [open, onDisclosureChange]);
  // saveSessionContext already announces the write to every mounted reader.
  const onSaved = () => setOpen(false);
  // Injection can end silently. Opening is handled by useNewFromDisclosure.
  useEffect(() => {
    if (open) void reload();
  }, [reload, session.status]);
  const stagedAgent = Boolean(data?.next_agent) && data?.revision !== data?.applied_revision;
  return (
    <Box data-session-context sx={{ minWidth: 0, pb: inlineLinks ? 0 : open ? 2 : 0 }}>
      {provenance && <SessionProvenance sessionId={session.id} />}
      {/* A handed-off session's work moved on: a further switch or new links
          from here would split it, but a fork with chosen options stays. */}
      {/* Flex gap, not Stack margins: the workbench wrapper and the form's
          target group are `display: contents` off the Desktop workbench, and
          margins on a box-less wrapper vanish, collapsing the fields together. */}
      <Stack spacing={inlineLinks ? uiSize(8) : 1.5} useFlexGap>
        {error && (
          <ContextNotice
            compact={inlineLinks}
            tone="error"
            action={
              inlineLinks ? (
                <Action variant="ghost" onClick={() => void reload()}>
                  Retry
                </Action>
              ) : (
                <Button onClick={() => void reload()}>Retry</Button>
              )
            }
          >
            {error}
          </ContextNotice>
        )}
        {data && !handedOff && (
          <>
            <ContextDelivery session={session} context={data} onResolved={onSaved} compact={inlineLinks} />
            {!inlineLinks && (
              <ServiceGate fn="session.context" session={session.id} block>
                <LinkedSessions
                  session={session}
                  context={data}
                  draft={draft}
                  onDraft={setDraft}
                  onSettled={reload}
                />
              </ServiceGate>
            )}
          </>
        )}
        <Box ref={actions} data-session-new-from-section>
          {!inlineLinks && (
            <Button
              startIcon={<ForkRightOutlined />}
              endIcon={<ExpandMore sx={{ transform: open ? "rotate(180deg)" : undefined }} />}
              aria-expanded={open}
              aria-keyshortcuts="Enter"
              disabled={!data}
              // Functional: a save that just closed the form may not have
              // re-rendered yet, and a stale `open` would close it again.
              onClick={toggleOpen}
              sx={{ justifyContent: "flex-start", textTransform: "none" }}
            >
              {handedOff ? "Fork" : "Replace or fork"}
            </Button>
          )}
          {data && stagedAgent && !open && !handedOff && (
            <PendingSwitch
              session={session}
              context={data}
              compact={inlineLinks}
              onBack={() => void reload()}
            />
          )}
        </Box>
        <Box
          data-context-workbench={inlineLinks && open ? "split" : undefined}
          sx={contextWorkbenchSx(inlineLinks, open)}
        >
          {data && open && (
            <NewSessionForm
              key={`${session.id}:${formGeneration}`}
              session={session}
              observed={data}
              compact={inlineLinks}
              footerTarget={footerTarget}
              sources={draft ?? pendingSources(data)}
              allowFork={allowFork && !session.system && !isManagedChild(session)}
              forkOnly={handedOff}
              initialForkPoint={requestedForkPoint}
              onContinued={() => {
                onSaved();
                // A staged choice applies to the next message: go write it.
                closeSessionSettings(session.id);
                requestComposerFocus(session.id);
              }}
              onForked={() => setOpen(false)}
              onRestart={() => setFormGeneration((value) => value + 1)}
            />
          )}
          {data && inlineLinks && !handedOff && (
            <ServiceGate fn="session.context" session={session.id} block>
              <LinkedSessions
                session={session}
                context={data}
                draft={draft}
                onDraft={setDraft}
                onSettled={reload}
                inline
              />
            </ServiceGate>
          )}
        </Box>
      </Stack>
    </Box>
  );
}

/** Desktop workbench: the new agent's form beside the session tree, held in
 *  view while the tree scrolls. Elsewhere the wrapper adds no box. */
function contextWorkbenchSx(inlineLinks: boolean, open: boolean): SxProps<Theme> {
  if (!inlineLinks) return { display: "contents" };
  return {
    display: "grid",
    gap: uiSize(12),
    gridTemplateColumns: "minmax(0, 1fr)",
    alignItems: "start",
    "@container run-config-pane (min-width: 760px)": open
      ? {
          gridTemplateColumns: "minmax(0, 1.15fr) minmax(0, 1fr)",
          "& > [data-new-session-editor]": { position: "sticky", top: 0, maxWidth: uiSize(560) },
        }
      : {},
  };
}

/** What the next prompt will read, whichever agent receives it. Like an
 *  attachment: each change applies at once and nothing runs until that prompt
 *  is sent, so there is nothing to save. A fork leaves this selection here. */
const LinkedSessions = memo(function LinkedSessions({
  session,
  context,
  draft,
  onDraft,
  onSettled,
  inline = false,
}: {
  session: SessionMeta;
  context: SessionContext;
  draft: string[] | null;
  onDraft: (draft: string[] | null) => void;
  onSettled: () => Promise<unknown>;
  inline?: boolean;
}): React.JSX.Element {
  const [error, setError] = useState("");
  const [recovering, setRecovering] = useState(false);
  const latest = useRef<string[] | null>(null);
  const applying = useRef(false);
  const revision = useRef(context.revision);
  if (!applying.current) revision.current = context.revision;
  const unresolved =
    context.delivery?.state === "preparing" || context.delivery?.state === "unknown";
  // Selections made while one saves collapse into the newest.
  const apply = async () => {
    if (applying.current) return;
    applying.current = true;
    setError("");
    try {
      while (latest.current) {
        const sources = latest.current;
        latest.current = null;
        const saved = await saveSessionContext(session.id, {
          revision: revision.current,
          sources,
          next_agent: context.next_agent && context.staged_agent
            ? {
                ...context.next_agent,
                agent_id: context.staged_agent.id,
                agent_revision: context.staged_agent.revision,
                overrides: context.staged_agent.overrides ?? null,
              }
            : context.next_agent,
        });
        revision.current = saved.revision;
        // Keep the selection on screen until the saved one replaces it.
        if (!latest.current) await onSettled();
      }
    } catch (cause) {
      latest.current = null;
      setRecovering(true);
      setError(cause instanceof Error ? cause.message : "Could not link sessions");
      await onSettled();
      setRecovering(false);
    } finally {
      applying.current = false;
      onDraft(null);
    }
  };
  return (
    <Stack spacing={inline ? uiSize(4) : 1} data-context-links>
      {!inline && (
        <Typography variant="caption" color="text.secondary">
          Link sessions · Read with your next prompt, no reply until then
        </Typography>
      )}
      <SessionContextPicker
        value={draft ?? pendingSources(context)}
        onChange={(next) => {
          onDraft(next);
          latest.current = next;
          trackLinkEdit(session.id, apply());
        }}
        disabled={unresolved || recovering}
        // Continuing makes this session a source of the new agent's context.
        exclude={context.next_agent ? undefined : session.id}
        inline={inline}
        maxSources={inline ? context.max_sources : 32}
      />
      {error && (
        <ContextNotice compact={inline} tone="error">
          {error}
        </ContextNotice>
      )}
    </Stack>
  );
});

function targetChanged(observed: SessionContext, snapshot: SessionContext) {
  return JSON.stringify(observed.next_agent) !== JSON.stringify(snapshot.next_agent) ||
    observed.delivery?.operation !== snapshot.delivery?.operation;
}

/** Where the work goes: one target, then either move the work there or keep
 *  both lines live. How history travels follows from the target. */
function NewSessionForm({
  session,
  observed,
  compact = false,
  footerTarget,
  sources,
  allowFork,
  forkOnly,
  initialForkPoint,
  onContinued,
  onForked,
  onRestart,
}: {
  session: SessionMeta;
  observed: SessionContext;
  compact?: boolean;
  footerTarget?: HTMLElement | null | undefined;
  sources: string[];
  allowFork: boolean;
  /** History: Replace would split the work that moved on; a fork keeps both. */
  forkOnly: boolean;
  initialForkPoint: ForkPointSelection | null;
  onContinued: () => void;
  onForked: () => void;
  /** Start over from the latest context. */
  onRestart: () => void;
}): React.JSX.Element {
  const [snapshot] = useState(observed);
  // Links are edited beside this form; only what it replaces is a conflict.
  const changedElsewhere = targetChanged(observed, snapshot);
  // Nothing chosen here yet: follow the change instead of asking for a
  // reopen. Once the form was used, its choices wait for an explicit Reload.
  const touched = useRef(false);
  const [advanced, setAdvanced] = useState(false);
  const [forkOpts, setForkOpts] = useState(() => ({
    inherit: snapshot.next_agent?.inherit_settings ?? true,
    uncommitted: session.status !== "busy" && session.status !== "starting",
  }));
  const inheritSettings = forkOpts.inherit;
  const setInheritSettings = (v: boolean) => setForkOpts((o) => ({ ...o, inherit: v }));
  const copyUncommitted = forkOpts.uncommitted;
  const setCopyUncommitted = (v: boolean) => setForkOpts((o) => ({ ...o, uncommitted: v }));
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const { liveOptions, machines, queued } = useSessionContextSettingsStore(session.id);
  const execution = sessionExecution(session);
  const choice = useAgentChoice(true, snapshot.staged_agent?.id ?? snapshot.next_agent?.agent_id, session.id, true, { session, liveOptions, staged: snapshot.staged_agent?.overrides ?? snapshot.next_agent?.overrides });
  // The new Matrix copies the source as it is, whatever these fields show.
  const kept = heldReason("session.forkTarget", session.id) !== undefined;
  const defaults = {
    project: snapshot.next_agent?.cwd || session.workspace_id || null,
    machine: snapshot.next_agent?.machine_id || execution.machineId || null,
    runtime_machine: snapshot.next_agent?.runtime_machine_id || session.machine_id || null,
    provider: choice.agent ? agentProvider(choice.agent) : snapshot.next_agent?.provider || session.provider,
  };
  const access = useCardAccess(!forkOnly && !choice.legacy && Boolean(choice.agent));
  const sourcePlacement = useProjectPlacement(true, machines, defaults, undefined, Boolean(choice.agent), access?.mode === "ready");
  const { placement, derived, retry } = useCreationPlacement(!forkOnly && !choice.legacy && Boolean(choice.agent), "", sourcePlacement, choice, access);
  const provider = placement.installation?.provider || defaults.provider;
  const sourceAccount = session.provider_account_id || "default";
  const sameInstallation = provider === defaults.provider &&
    (!placement.runtimeMachineId || placement.runtimeMachineId === defaults.runtime_machine);
  const subscription = useSwitchSubscription(
    provider,
    choice.legacy && sameInstallation ? snapshot.next_agent?.provider_account_id || sourceAccount : "",
    choice.legacy,
  );
  const account = choice.agent?.account_id ?? subscription.value;
  const desktop = useSurfaceProfile().kind === "desktop";
  const unresolved =
    observed.delivery?.state === "preparing" || observed.delivery?.state === "unknown";
  const presets = installationPresetsForAccount(provider, placement.installation, subscription.data, account);
  const [legacyPreset, setPreset] = useTargetPreset(snapshot.next_agent, provider, session.provider, presets);
  const preset = choice.legacy ? legacyPreset : "";
  const validPreset = !preset || presets.some((entry) => `${provider}/${entry.id}` === preset);
  const sameAccount = provider === session.provider && account === sourceAccount;
  const targetGen = placement.installation?.installed.generation_digest ?? "";
  const [rawOverrides, setOverrides] = useScopedForkOverrides(
    JSON.stringify([
      placement.installation?.value ?? "",
      targetGen,
      placement.machineId,
      placement.runtimeMachineId,
      subscription.value,
    ]),
  );
  const target = useForkTargetOptions(
    session.id,
    {
      provider,
      account: subscription.value,
      machineId: placement.machineId,
      runtimeMachineId: placement.runtimeMachineId || null,
      generationDigest: targetGen,
      cwd: placement.project?.projectId || "",
      preset,
      inherit: inheritSettings,
    },
    sameAccount &&
      (placement.runtimeMachineId || placement.machineId) === session.machine_id &&
      (!targetGen || targetGen === (session.provider_generation_digest ?? ""))
      ? liveOptions
      : undefined,
    Boolean(choice.legacy && subscription.value && placement.installation),
  );
  const overrideState = resolveForkOverrides(rawOverrides, target.loadedOptions);
  const nextAgent = {
    provider,
    provider_account_id: account,
    ...choice.selection,
    ...(derived && choice.agent ? { agent_id: choice.agent.id, agent_revision: choice.agent.revision } : {}),
    machine_id: placement.machineId,
    runtime_machine_id: placement.runtimeMachineId || null,
    cwd: placement.project?.projectId || "",
    preset: preset || null,
    inherit_settings: inheritSettings,
    ...(Object.keys(overrideState.submitted).length > 0 ? { config: overrideState.submitted } : {}),
  };
  // Worktrees live on the execution Machine, per project.
  const sameHome =
    nextAgent.cwd === (session.workspace_id || "") &&
    nextAgent.machine_id === (execution.machineId || null);
  const targetMachine = machines.find(
    (machine) => machine.id === (kept ? session.machine_id : nextAgent.machine_id),
  );
  const copiesWorktree = (kept || sameHome) && Boolean(targetMachine?.capabilities?.native_fork);
  const supportsWorkspaceMode =
    copiesWorktree && Boolean(targetMachine?.capabilities?.fork_workspace_mode);
  // A fork stays in this session's project and Machines.
  const samePlacement = kept ||
    sameHome && (nextAgent.runtime_machine_id || session.machine_id) === session.machine_id;
  const submittedRunning = observed.injection_pending === true && session.status === "busy";
  const replaceWaits = submittedRunning;
  const allPoints = useSessionForkPoints(session, initialForkPoint);
  // Only the named answers of a worker can be found again in its own copy.
  const forkPoints = kept
    ? { ...allPoints, turns: allPoints.turns.filter((turn) => turn.messageId) }
    : allPoints;
  const selectedTurn = allowFork && samePlacement ? forkPoints.selectedTurn : null;
  const { forkMode, sourceBusy, waitForTurn, forkWaits, executeFork } =
    useSettingsForkPlan({
      session,
      machines,
      supportsWorkspaceMode,
      sourceAccount,
      ...(kept
        ? { provider: session.provider, account: sourceAccount, preset: "", inheritSettings: true }
        : {
            provider,
            agentId: choice.selection?.agent_id,
            agentOverrides: choice.selection?.overrides,
            account,
            preset,
            inheritSettings,
          }),
      overrides: choice.legacy && !kept ? overrideState.submitted : {},
      copyUncommitted,
      queued,
      selectedTurn,
      onForked,
    });
  // The first send needs this session as a source unless it was removed from
  // an already staged continuation.
  const continueSources =
    snapshot.next_agent || sources.includes(session.id) ? sources : [session.id, ...sources];
  const full = continueSources.length > observed.max_sources;
  const ready = placement.ready && (choice.legacy ? subscription.allowed && validPreset && overrideState.ready : Boolean(choice.selection));
  const locked = busy || changedElsewhere || unresolved;
  useEffect(() => {
    if (changedElsewhere && !touched.current && !busy) onRestart();
  }, [changedElsewhere, busy]);
  useEffect(() => setError(""), [queued, session.status]);
  const run = async (action: () => Promise<void>, failure: string) => {
    setBusy(true);
    setError("");
    try {
      await action();
    } catch (cause) {
      if (derived) retry();
      setError(cause instanceof Error ? cause.message : failure);
    } finally {
      setBusy(false);
    }
  };
  const continueWork = () =>
    run(async () => {
      await saveSessionContext(session.id, {
        revision: observed.revision,
        sources: continueSources,
        next_agent: nextAgent,
      });
      onContinued();
    }, "Could not save context");
  const forkWork = () => run(executeFork, "Fork failed");
  const canReplace = !kept && !forkOnly && !selectedTurn && !locked && ready && !full && !replaceWaits;
  const canFork = allowFork && !locked && samePlacement && !forkWaits &&
    (kept ? forkMode === "fork" : ready);
  const feedback = buildNewSessionActionFeedback({
    targetLabel: choice.agent?.name ?? placement.installation?.label ?? provider,
    queued, forkOnly, allowFork, canReplace, canFork, samePlacement, forkMode, submittedRunning,
    forkWaits, unresolved, changedElsewhere, busy, selectedTurn: selectedTurn !== null, full,
    placementReady: placement.ready, legacy: choice.legacy,
    subscriptionAllowed: subscription.allowed, validPreset, overridesReady: overrideState.ready,
  });
  const actions = (
    <NewSessionActions
      {...{ desktop, compact, forkOnly, allowFork, canReplace, canFork, busy, ...feedback }}
      {...(kept ? { replaceReason: undefined } : {})}
      emphasizeFork={selectedTurn !== null}
      replaceSession={session.id}
      onReplace={continueWork}
      onFork={forkWork}
    />
  );
  return (
    <NewSessionFormLayout
      {...{
        compact,
        changedElsewhere,
        onRestart,
        validPreset,
        full,
        forkOnly,
        submittedRunning,
        queued,
        forkMode,
        allowFork,
        samePlacement,
        selectedTurn,
        error,
        footerTarget,
        actions,
      }}
      onTouched={() => { touched.current = true; }}
      fields={{
        choice,
        keptBy: kept ? session.id : undefined,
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
        savedInherit: snapshot.next_agent?.inherit_settings ?? true,
        sourceProvider: session.provider,
      }}
    />
  );
}

/** The last send, when it needs attention: failed, or unknown after a lost
 *  reply. */
function ContextDelivery({
  session,
  context,
  onResolved,
  compact = false,
}: {
  session: SessionMeta;
  context: SessionContext;
  onResolved: () => void;
  compact?: boolean;
}): React.JSX.Element | null {
  const [resolving, setResolving] = useState(false);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState("");
  const receipt = context.delivery;
  if (!receipt || receipt.state === "accepted") return null;
  const unresolved = receipt.state === "preparing" || receipt.state === "unknown";
  return (
    <>
      <ContextNotice compact={compact} tone={receipt.state === "failed" ? "error" : "warning"}>
        {error ||
          receipt.error ||
          (receipt.state === "failed"
            ? "The message was not submitted. Update these choices or clear them to keep using this agent."
            : "The previous send is being checked. Inspect the destination before doing anything again.")}
        {receipt.session_id !== session.id && (
          compact ? (
            <Action
              variant="ghost"
              onClick={() =>
                openContextDestination(receipt, session.id, {
                  sourceHandoffResumed: Boolean(context.handoff_resumed || session.handoff_resumed),
                })
              }
            >
              Open destination
            </Action>
          ) : (
            <Button
              size="small"
              onClick={() =>
                openContextDestination(receipt, session.id, {
                  sourceHandoffResumed: Boolean(context.handoff_resumed || session.handoff_resumed),
                })
              }
            >
              Open destination
            </Button>
          )
        )}
        {unresolved && (
          compact ? <Action variant="ghost" onClick={() => setResolving(true)}>Resolve interrupted send…</Action> : <Button size="small" onClick={() => setResolving(true)}>Resolve interrupted send…</Button>
        )}
      </ContextNotice>
      <ConfirmSheet
        open={resolving}
        onClose={() => setResolving(false)}
        title="Keep this agent after checking the send?"
        actions={
          <>
            <Button onClick={() => setResolving(false)}>Keep checking</Button>
            <Button
              color="warning"
              disabled={saving}
              onClick={() => {
                setSaving(true);
                void saveSessionContext(session.id, {
                  revision: context.revision,
                  sources: [],
                  next_agent: null,
                  resolve_operation: receipt.operation,
                })
                  .then(() => {
                    setResolving(false);
                    onResolved();
                  })
                  .catch((cause: unknown) =>
                    setError(cause instanceof Error ? cause.message : "Could not resolve send"),
                  )
                  .finally(() => setSaving(false));
              }}
            >
              Keep this agent
            </Button>
          </>
        }
      >
        <Typography>
          Inspect the destination conversation first. This clears only this session’s pending
          selection. It preserves the destination and its files, and does not cancel or resend any
          message. An uncertain send may have completed.
        </Typography>
      </ConfirmSheet>
    </>
  );
}

/** The collapsed summary of a saved switch, with Back until the next send. */
function PendingSwitch({
  session,
  context,
  onBack,
  compact = false,
}: {
  session: SessionMeta;
  context: SessionContext;
  onBack: () => void;
  compact?: boolean;
}): React.JSX.Element {
  const { data: accounts } = useSubscriptionAccounts();
  const [busy, setBusy] = useState(false);
  const [failure, setFailure] = useState("");
  const next = context.next_agent;
  const text = next
    ? `Switching to ${
        accountIdentity(accounts, next.provider, next.provider_account_id).label
      } on your next message`
    : "Linked context will be read on your next message";
  const back = () => {
    setBusy(true);
    setFailure("");
    void saveSessionContext(session.id, {
      revision: context.revision,
      ...withoutAgentSwitch(context, session.id),
    })
      .catch((error: unknown) =>
        setFailure(error instanceof Error ? error.message : "Could not go back"),
      )
      .finally(() => {
        setBusy(false);
        onBack();
      });
  };
  if (compact)
    return (
      <Stack direction="row" alignItems="center" gap={uiSize(4)} data-session-pending-switch>
        <Text role="caption" tone={failure ? "error" : "muted"} truncate>
          {failure || text}
        </Text>
        <ChromeAction
          label="Back"
          icon={<ArrowBack />}
          text="Back"
          disabled={busy}
          onClick={back}
        />
      </Stack>
    );
  return (
    <Stack
      direction="row"
      alignItems="center"
      spacing={0.5}
      data-session-pending-switch
      sx={{ minWidth: 0 }}
    >
      <Typography
        variant="caption"
        color={failure ? "error" : "text.secondary"}
        noWrap
        sx={{ minWidth: 0 }}
        title={failure || text}
      >
        {failure || text}
      </Typography>
      <Button
        size="small"
        disabled={busy}
        data-session-switch-back
        onClick={back}
        sx={{ flexShrink: 0, minWidth: 0, textTransform: "none" }}
      >
        Back
      </Button>
    </Stack>
  );
}
