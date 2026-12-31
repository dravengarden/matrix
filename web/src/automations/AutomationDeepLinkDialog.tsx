import { ExternalSignInButton } from "../auth/ExternalSignInButton";
import { isRecentProductAuthRequired } from "../auth/authApi";
import { newServiceOnly } from "../auth/probeLater";
import { rememberReview, takeReview } from "./reviewReturn";
import { useAgents } from "../agents/useAgents";
import type { AgentBinding } from "../api/agents";
import { Alert, Box, Button, Chip, Stack, Typography } from "@mui/material";
import { useCallback, useEffect, useState } from "react";
import { useProductAuth } from "../auth/ProductAuthGate";
import { retryWithRecentProductAuth } from "../auth/recentAuth";
import { Sheet } from "../Sheet";
import {
  type AutomationDeepLinkTarget,
  type AutomationIntentResponse,
  type AutomationRecordDto,
  type AutomationRunDetailResponse,
  automationApi,
  clearAutomationDeepLinkSearch,
  parseAutomationDeepLink,
} from "./automationApi";

function AutomationAgent({ binding }: { binding: AgentBinding }) {
  const { agents } = useAgents(Boolean(binding.agent_id));
  if (!agents || !binding.agent_id) return null;
  const agent = agents.find((item) => item.id === binding.agent_id);
  return <Chip size="small" label={`${agent?.name ?? binding.agent_id} · revision ${binding.agent_revision ?? "unknown"}${binding.agent_changed ? " · Agent changed" : ""}`} />;
}

function formatActionLabel(action: string): string {
  switch (action) {
    case "approve":
      return "Approve & Activate Revision";
    case "reject":
      return "Reject Staged Revision";
    case "resume_circuit":
      return "Resume Automation";
    case "archive":
      return "Archive Automation";
    default:
      return action;
  }
}

function parseContextFiles(raw: string | undefined): Array<[string, string]> {
  if (!raw) return [];
  try {
    const parsed = JSON.parse(raw) as Record<string, string>;
    return Object.entries(parsed).sort(([a], [b]) => a.localeCompare(b));
  } catch {
    return [];
  }
}

function RestageNotice({ automation }: { automation: AutomationRecordDto }) {
  if (!automation.restage_reason) return null;
  return <Alert severity="warning">{automation.restage_reason}</Alert>;
}

function IntentApprovalBody({
  intentData,
  doneMessage,
  submitting,
  onClose,
  onConfirm,
}: {
  intentData: AutomationIntentResponse;
  doneMessage: string | null;
  submitting: boolean;
  onClose: () => void;
  onConfirm: () => void;
}) {
  const needsSignIn = newServiceOnly() && !intentData.step_up_fresh;
  const [redirectError, setRedirectError] = useState<string | null>(null);
  const files = parseContextFiles(intentData.revision?.context_files_json);
  return (
    <>
      {redirectError && <Alert severity="error">{redirectError}</Alert>}
      <RestageNotice automation={intentData.automation} />
      {intentData.colocated_trusted_unattended && (
        <Alert severity="warning">
          <strong>Colocated Trusted Unattended Disclosure:</strong> This Automation runs with
          host-user authority (`trusted_unattended`) on a Machine colocated with the Controller.
          Only approve scripts and prompts you have fully reviewed below.
        </Alert>
      )}
      {!intentData.step_up_fresh && !doneMessage && (
        <Alert severity="info">
          {needsSignIn
            ? "Sign in again, then review this revision and confirm. Signing in alone makes no changes."
            : "Fresh Passkey or primary login step-up verification will be requested when you confirm."}
        </Alert>
      )}
      <Stack direction="row" spacing={1} flexWrap="wrap" useFlexGap>
        <AutomationAgent binding={intentData.revision?.agent_id ? intentData.revision : intentData.automation} />
        <Chip size="small" label={intentData.automation.slug} />
        <Chip size="small" label={`State: ${intentData.automation.state}`} />
        {intentData.revision && (
          <>
            <Chip size="small" label={`Profile: ${intentData.revision.execution_profile}`} />
            <Chip size="small" label={`Provider: ${intentData.revision.provider_id}`} />
            <Chip size="small" label={`Machine: ${intentData.revision.execution_machine_id}`} />
          </>
        )}
      </Stack>
      {intentData.revision && (
        <Stack spacing={1.5} sx={{ overflowWrap: "anywhere" }}>
          <Typography variant="caption" color="text.secondary" sx={{ fontFamily: "monospace" }}>
            Revision {intentData.revision.id} · Def {intentData.revision.definition_digest}
            {intentData.revision.context_tree_digest && ` · Tree ${intentData.revision.context_tree_digest}`}
          </Typography>
          <Typography variant="caption" color="text.secondary" sx={{ fontFamily: "monospace" }}>
            {intentData.revision.execution_machine_fingerprint && `Exec FP: ${intentData.revision.execution_machine_fingerprint} · `}
            Workspace: {intentData.revision.workspace_canonical_path || "(context_only)"}
          </Typography>
          {files.map(([rel, content]) => (
            <Box key={rel}>
              <Typography variant="subtitle2" sx={{ fontFamily: "monospace" }}>
                {rel}
              </Typography>
              <Box
                component="pre"
                sx={{
                  p: 1.5,
                  m: 0,
                  mt: 0.5,
                  borderRadius: 1,
                  bgcolor: "action.hover",
                  fontSize: "0.75rem",
                  overflowX: "auto",
                  maxHeight: 240,
                }}
              >
                {content}
              </Box>
            </Box>
          ))}
        </Stack>
      )}
      <Stack direction="row" spacing={1} justifyContent="flex-end">
        <Button onClick={onClose} disabled={submitting}>
          Close
        </Button>
        {!doneMessage && needsSignIn && (
          <ExternalSignInButton
            href="/auth/sign-in"
            variant="contained"
            onRedirectError={setRedirectError}
            onClick={(event) => {
              try {
                rememberReview(location.search, sessionStorage, Date.now());
              } catch {
                event.preventDefault();
                setRedirectError("Could not save the review link. Allow tab storage and try again.");
              }
            }}
          >
            Sign in again
          </ExternalSignInButton>
        )}
        {!doneMessage && !needsSignIn && (
          <Button
            variant="contained"
            color={
              intentData.intent.action === "archive" || intentData.intent.action === "reject"
                ? "warning"
                : "primary"
            }
            onClick={onConfirm}
            disabled={submitting}
          >
            {submitting ? "Confirming…" : formatActionLabel(intentData.intent.action)}
          </Button>
        )}
      </Stack>
    </>
  );
}

function RunHandoffBody({
  runData,
  submitting,
  onClose,
  onMarkSeen,
  onContinue,
}: {
  runData: AutomationRunDetailResponse;
  submitting: boolean;
  onClose: () => void;
  onMarkSeen: () => void;
  onContinue: () => void;
}) {
  return (
    <>
      <RestageNotice automation={runData.automation} />
      {runData.colocated_trusted_unattended && (
        <Alert severity="warning">
          <strong>Colocated Trusted Unattended:</strong> Executed under host-user authority on a
          Machine colocated with the Controller.
        </Alert>
      )}
      <Stack direction="row" spacing={1} flexWrap="wrap" useFlexGap>
        <AutomationAgent binding={runData.revision?.agent_id ? runData.revision : runData.automation} />
        <Chip size="small" label={runData.automation.slug} />
        <Chip size="small" label={`Run: ${runData.run.state}`} />
        {runData.run.seen_at_ms ? (
          <Chip size="small" label="Seen" />
        ) : (
          <Chip size="small" color="primary" label="Unread" />
        )}
      </Stack>
      {runData.run.headline && <Typography variant="subtitle1">{runData.run.headline}</Typography>}
      {runData.run.summary_md && (
        <Box
          component="pre"
          sx={{
            p: 1.5,
            m: 0,
            borderRadius: 1,
            bgcolor: "action.hover",
            fontSize: "0.8rem",
            whiteSpace: "pre-wrap",
            overflowX: "auto",
            maxHeight: 280,
          }}
        >
          {runData.run.summary_md}
        </Box>
      )}
      {runData.run.error_code && (
        <Alert severity="error">
          {runData.run.error_code}: {runData.run.error_detail ?? "Run failed"}
        </Alert>
      )}
      <Stack direction="row" spacing={1} justifyContent="flex-end">
        <Button onClick={onClose} disabled={submitting}>
          Close
        </Button>
        {!runData.run.seen_at_ms && (
          <Button variant="outlined" onClick={onMarkSeen} disabled={submitting}>
            Mark Seen
          </Button>
        )}
        <Button variant="contained" onClick={onContinue} disabled={submitting}>
          Continue in Session
        </Button>
      </Stack>
    </>
  );
}

export function AutomationDeepLinkDialog() {
  const [target, setTarget] = useState<AutomationDeepLinkTarget | null>(() =>
    typeof window !== "undefined" ? parseAutomationDeepLink(window.location.search) : null,
  );
  useEffect(() => {
    if (!newServiceOnly()) return;
    try {
      const search = takeReview(sessionStorage, Date.now());
      if (!search || location.pathname !== "/" || location.search || location.hash) return;
      history.replaceState(history.state, "", search);
      setTarget(parseAutomationDeepLink(search));
    } catch { /* Storage can be disabled. Keep the current page. */ }
  }, []);
  const handleClose = useCallback((): void => {
    setTarget(null);
    const nextSearch = clearAutomationDeepLinkSearch(window.location.search);
    window.history.replaceState(null, "", `${window.location.pathname}${nextSearch}${window.location.hash}`);
  }, []);
  return target ? <ActiveAutomationDeepLinkDialog target={target} onClose={handleClose} /> : null;
}

function ActiveAutomationDeepLinkDialog({ target, onClose }: {
  target: AutomationDeepLinkTarget;
  onClose(): void;
}) {
  const { reauthenticate } = useProductAuth();
  const [intentData, setIntentData] = useState<AutomationIntentResponse | null>(null);
  const [runData, setRunData] = useState<AutomationRunDetailResponse | null>(null);
  const [loading, setLoading] = useState(false);
  const [submitting, setSubmitting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [doneMessage, setDoneMessage] = useState<string | null>(null);

  useEffect(() => {
    let active = true;
    setLoading(true);
    setError(null);
    setDoneMessage(null);
    const load = target.intentId
      ? automationApi.getIntent(target.automationId, target.intentId).then((data) => {
          if (active) {
            setIntentData(data);
            setRunData(null);
          }
        })
      : target.runId
        ? automationApi.getRun(target.automationId, target.runId).then((data) => {
            if (active) {
              setRunData(data);
              setIntentData(null);
            }
          })
        : Promise.resolve();
    void load
      .catch((err: unknown) => {
        if (active) setError(err instanceof Error ? err.message : "Failed to load Automation");
      })
      .finally(() => {
        if (active) setLoading(false);
      });
    return () => {
      active = false;
    };
  }, [target]);

  const handleConfirmIntent = useCallback(async (): Promise<void> => {
    if (!intentData) return;
    setSubmitting(true);
    setError(null);
    try {
      const confirm = () => automationApi.confirmActionWithFreshChallenge(intentData.automation.id, {
        action: intentData.intent.action,
        revision_id: intentData.intent.revision_id,
        operation_id: intentData.intent.operation_id,
      });
      if (newServiceOnly()) await confirm();
      else await retryWithRecentProductAuth(confirm, reauthenticate, {
        purpose: "recent", resumeLabel: formatActionLabel(intentData.intent.action),
      });
      setDoneMessage(`Confirmed: ${formatActionLabel(intentData.intent.action)}`);
    } catch (err: unknown) {
      if (newServiceOnly() && isRecentProductAuthRequired(err)) {
        setIntentData({ ...intentData, step_up_fresh: false });
      } else {
        setError(err instanceof Error ? err.message : "Confirmation failed");
      }
    } finally {
      setSubmitting(false);
    }
  }, [intentData, reauthenticate]);

  const handleMarkSeen = useCallback(async (): Promise<void> => {
    if (!runData) return;
    setSubmitting(true);
    setError(null);
    try {
      const res = await automationApi.markRunSeen(runData.automation.id, runData.run.id);
      setRunData({ ...runData, run: res.run });
      setDoneMessage("Run marked as seen.");
    } catch (err: unknown) {
      setError(err instanceof Error ? err.message : "Failed to mark run seen");
    } finally {
      setSubmitting(false);
    }
  }, [runData]);

  const handleContinueInSession = useCallback(async (): Promise<void> => {
    if (!runData) return;
    setSubmitting(true);
    setError(null);
    try {
      const res = await automationApi.continueRun(runData.automation.id, runData.run.id);
      if (typeof window !== "undefined") window.location.assign(res.url);
    } catch (err: unknown) {
      setError(err instanceof Error ? err.message : "Failed to open interactive handoff session");
      setSubmitting(false);
    }
  }, [runData]);

  const title = intentData
    ? formatActionLabel(intentData.intent.action)
    : runData
      ? `Automation Run · ${runData.automation.title}`
      : "Matrix Automation";

  return (
    <Sheet open onClose={onClose} title={title}>
      <Stack spacing={2} sx={{ p: 2, maxHeight: "75vh", overflowY: "auto" }}>
        {loading && <Typography variant="body2">Loading Automation details…</Typography>}
        {error && <Alert severity="error">{error}</Alert>}
        {doneMessage && <Alert severity="success">{doneMessage}</Alert>}
        {intentData && (
          <IntentApprovalBody
            intentData={intentData}
            doneMessage={doneMessage}
            submitting={submitting}
            onClose={onClose}
            onConfirm={() => void handleConfirmIntent()}
          />
        )}
        {runData && (
          <RunHandoffBody
            runData={runData}
            submitting={submitting}
            onClose={onClose}
            onMarkSeen={() => void handleMarkSeen()}
            onContinue={() => void handleContinueInSession()}
          />
        )}
      </Stack>
    </Sheet>
  );
}
