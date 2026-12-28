import { heldReason } from "../service/serviceFunctions";
import { ExpandMore, Refresh } from "@mui/icons-material";
import {
  Box,
  ButtonBase,
  Collapse,
  Divider,
  LinearProgress,
  List,
  Typography,
} from "@mui/material";
import { resolveProviderAuthenticationPresentation } from "@cowboy/provider-ui";
import { useCallback, useEffect, useId, useState } from "react";
import { haptic } from "../haptic";
import { NetworkIconButton } from "../NetworkActionFeedback";
import type { SessionMeta } from "../protocol";
import { currentProviderEntry, useProviderCatalog } from "../providerCatalog";
import { SessionProviderAccess } from "../ProviderManagement";
import { providerName } from "../providerPresentation";
import { SessionAccountDetails } from "../SessionAccountDetails";
import {
  sessionProviderFacts,
  sessionProviderManageLabel,
  sessionProviderNeedsAttention,
  sessionProviderShowsUsage,
  sessionProviderSummary,
  sessionProviderUsageEmptyMessage,
  sessionProviderUsageRows,
} from "../sessionSettingsPresentation";
import { loadUsageSnapshot, requestUsageRefresh, useComposerSheetUsageSnapshot } from "./useComposerSheetStore";
import { providerUsage, providerUsageAccount, usageRefreshing } from "../usageLimits";
import { SheetDetailRow } from "./ComposerSheetControls";

function ServiceSessionProviderDetails({
  panelId,
  expanded,
  session,
  entry,
  facts,
  ready,
  actionsOpen,
  manageLabel,
  onToggleActions,
}: {
  panelId: string;
  expanded: boolean;
  session: SessionMeta;
  entry: ReturnType<typeof currentProviderEntry>;
  facts: ReturnType<typeof sessionProviderFacts>;
  ready: boolean;
  actionsOpen: boolean;
  manageLabel: string;
  onToggleActions: () => void;
}): React.JSX.Element {
  return (
        <Collapse id={panelId} in={expanded}>
          <Box sx={{ pt: 0.5 }}>
            {entry && (
              <Typography
                variant="caption"
                color="text.secondary"
                sx={{
                  display: "block",
                  px: 0.5,
                  pb: 0.25,
                  lineHeight: 1.4,
                }}
              >
                {entry.manifest.display.summary}
              </Typography>
            )}
            {entry && (
              <List dense disablePadding>
                {facts.map((row) => (
                  <SheetDetailRow
                    key={row.label}
                    label={row.label}
                    value={row.value}
                    mono={row.mono === true}
                  />
                ))}
                {sessionProviderShowsUsage({
                  ready,
                  ...(entry.manifest.host.account_usage?.provider
                    ? {
                      accountUsageProvider:
                        entry.manifest.host.account_usage.provider,
                    }
                    : {}),
                }) && (
                  <SessionProviderUsage
                    provider={session.provider}
                    {...(session.provider_version === undefined
                      ? {}
                      : { providerVersion: session.provider_version })}
                    {...(session.provider_generation_digest === undefined
                      ? {}
                      : {
                        providerDigest: session.provider_generation_digest,
                      })}
                  />
                )}
              </List>
            )}
            {ready && (
              <ButtonBase
                aria-label={actionsOpen
                  ? `Collapse ${manageLabel.toLowerCase()}`
                  : `Expand ${manageLabel.toLowerCase()}`}
                aria-expanded={actionsOpen}
                onClick={onToggleActions}
                sx={{
                  width: "100%",
                  minHeight: 44,
                  px: 0.5,
                  mt: 0.25,
                  borderRadius: 1.5,
                  justifyContent: "space-between",
                  color: "text.secondary",
                  textAlign: "left",
                  "&:active": { bgcolor: "action.hover" },
                }}
              >
                <Typography variant="body2" sx={{ fontWeight: 650 }}>
                  {manageLabel}
                </Typography>
                <ExpandMore
                  fontSize="small"
                  sx={{
                    flexShrink: 0,
                    transform: actionsOpen ? "rotate(180deg)" : "none",
                    transition: (theme) =>
                      theme.transitions.create("transform"),
                  }}
                />
              </ButtonBase>
            )}
            <Collapse in={!ready || actionsOpen} unmountOnExit>
              <Box sx={{ pt: 0.5 }}>
                <SessionProviderAccess providerId={session.provider} />
              </Box>
            </Collapse>
          </Box>
        </Collapse>
  );
}


export function SessionProviderSection({
  session,
}: {
  session: SessionMeta;
}): React.JSX.Element {
  return <>
    <SessionAccountDetails session={session} />
    {!heldReason("session.signIn", session.id) && (!session.provider_account_id || session.provider_account_id === "default") &&
      <ServiceSessionProviderSection session={session} />}
  </>;
}

export function ServiceSessionProviderSection({ session }: { session: SessionMeta }): React.JSX.Element {
  const { catalog } = useProviderCatalog();
  const entry = currentProviderEntry(
    session.provider,
    session.provider_version,
    session.provider_generation_digest,
  );
  const auth = catalog?.authentications.find((status) =>
    status.provider_id === session.provider ||
    status.authentication_scope === entry?.authentication_scope
  );
  const required = entry?.manifest.authentication.required === true;
  const ready = !required || auth?.authentication_state === "ready";
  const needsAttention = sessionProviderNeedsAttention({
    catalogReady: catalog !== null,
    required,
    ready,
  });
  const [expanded, setExpanded] = useState(true);
  const [actionsOpen, setActionsOpen] = useState(needsAttention);
  useEffect(() => {
    if (needsAttention) setExpanded(true);
    setActionsOpen(needsAttention);
  }, [needsAttention, session.id]);
  const presentation = entry
    ? resolveProviderAuthenticationPresentation(entry.manifest.authentication)
    : "none";
  const facts = entry
    ? sessionProviderFacts({
      vendor: entry.manifest.display.vendor,
      version: entry.provider_version,
      ...(ready && auth?.account_label
        ? { accountLabel: auth.account_label }
        : {}),
    })
    : [];
  const manageLabel = sessionProviderManageLabel(
    presentation === "none" ? "none" : presentation,
  );
  const summary = sessionProviderSummary({
    displayName: providerName(
      session.provider,
      session.provider_version,
      session.provider_generation_digest,
    ),
    required,
    ready,
    ...(auth?.account_label ? { accountLabel: auth.account_label } : {}),
    presentation: presentation === "none" ? "none" : presentation,
  });
  const panelId = useId();
  return (
    <>
      <Divider />
      <Box sx={{ py: 0.75 }}>
        <ButtonBase
          aria-label={expanded
            ? "Collapse provider"
            : "Expand provider"}
          aria-expanded={expanded}
          aria-controls={panelId}
          onClick={(): void => {
            haptic();
            setExpanded((current) => !current);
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
            <Typography variant="body2" sx={{ fontWeight: 650 }}>
              Provider
            </Typography>
            <Typography
              variant="caption"
              color={needsAttention ? "warning.main" : "text.secondary"}
              sx={{ display: "block", lineHeight: 1.35 }}
            >
              {summary}
            </Typography>
          </Box>
          <ExpandMore
            fontSize="small"
            sx={{
              flexShrink: 0,
              transform: expanded ? "rotate(180deg)" : "none",
              transition: (theme) => theme.transitions.create("transform"),
            }}
          />
        </ButtonBase>
        <ServiceSessionProviderDetails
          panelId={panelId}
          expanded={expanded}
          session={session}
          entry={entry}
          facts={facts}
          ready={ready}
          actionsOpen={actionsOpen}
          manageLabel={manageLabel}
          onToggleActions={(): void => {
            haptic();
            setActionsOpen((current) => !current);
          }}
        />
      </Box>
    </>
  );
}


export function SessionProviderUsage({
  provider,
  providerVersion,
  providerDigest,
}: {
  provider: string;
  providerVersion?: string;
  providerDigest?: string;
}): React.JSX.Element {
  // Controller-owned usage shared by every surface and device.
  const snapshot = useComposerSheetUsageSnapshot();
  const [error, setError] = useState<string | null>(null);
  const [clock, setClock] = useState(() => Date.now());
  useEffect(() => {
    const timer = globalThis.setInterval(() => setClock(Date.now()), 30_000);
    return (): void => globalThis.clearInterval(timer);
  }, []);
  useEffect(() => setClock(Date.now()), [snapshot]);
  const account = providerUsageAccount(provider, providerVersion, providerDigest);
  const refreshing = account !== undefined && usageRefreshing(snapshot, account);
  const load = useCallback(async (manual: boolean): Promise<void> => {
    if (manual) {
      if (!account) {
        throw new Error("Usage is unavailable for this session's Provider.");
      }
      await requestUsageRefresh(account);
    } else {
      await loadUsageSnapshot();
    }
    setError(null);
  }, [account]);
  useEffect(() => {
    const ctrl = new AbortController();
    void loadUsageSnapshot(ctrl.signal).catch((cause: unknown) => {
      if (ctrl.signal.aborted) return;
      setError(cause instanceof Error ? cause.message : "Could not load usage");
    });
    return (): void => ctrl.abort();
  }, [provider]);
  const usage = providerUsage(
    snapshot,
    provider,
    providerVersion,
    providerDigest,
  );
  const rows = sessionProviderUsageRows(usage, clock);
  const refresh = (
    <NetworkIconButton
      aria-label="Refresh provider usage"
      size="small"
      reliableTouch
      networkAction={() => load(true)}
      disabled={refreshing}
      sx={{
        width: "2.75em",
        height: "2.75em",
        p: 0,
        color: "text.secondary",
        "& .MuiSvgIcon-root": { fontSize: "1em" },
      }}
    >
      <Refresh />
    </NetworkIconButton>
  );
  if (error) {
    return <SheetDetailRow label="Usage" value={error} action={refresh} />;
  }
  if (!snapshot) {
    return <SheetDetailRow label="Usage" value="Loading…" />;
  }
  if (rows.length === 0) {
    return (
      <SheetDetailRow
        label="Usage"
        value={sessionProviderUsageEmptyMessage(usage)}
        action={refresh}
      />
    );
  }
  return (
    <>
      {rows.map((row) => (
        <Box key={row.id}>
          <SheetDetailRow
            label={row.label}
            value={row.value}
            action={row.id === "usage-updated" ? refresh : undefined}
          />
          {row.remaining !== undefined && (
            <LinearProgress
              variant="determinate"
              value={row.remaining}
              aria-label={`${row.label} remaining`}
              sx={{
                height: 5,
                mb: 0.75,
                borderRadius: 99,
                bgcolor: "action.selected",
                "& .MuiLinearProgress-bar": { borderRadius: 99 },
              }}
            />
          )}
        </Box>
      ))}
    </>
  );
}

