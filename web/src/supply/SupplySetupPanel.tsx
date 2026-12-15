import { Box, Button, Chip, Stack, TextField, Typography } from "@mui/material";
import { useMemo, useState } from "react";
import {
  BUILTIN_ADD_ACCOUNT_CATALOG,
  canOfferQuickCreateAgent,
  filterAndPageOfferings,
  formatSupplyLabel,
  isFencedManualOnlyOffering,
  searchAddAccountCatalog,
  type CustomEndpointDraft,
  type CustomEndpointSummary,
  type RelaceGrantDraft,
  type RelaceGrantSummary,
  type ServingHostPinInput,
  type SupplyAccount,
  type SupplyAgentRef,
  type SupplyFeedback,
  type SupplyOffering,
  type SupplyProvider,
} from "./supplyModel";
import {
  CustomEndpointSection,
  RelaceGrantsSection,
  ServingHostPinBox,
} from "./SupplySetupSections";

export interface OfferingsServerPaging {
  readonly page: number;
  readonly hasPrev: boolean;
  readonly hasNext: boolean;
  readonly loading?: boolean | undefined;
  readonly onPrev: () => void;
  readonly onNext: () => void;
}

export interface SupplySetupPanelProps {
  readonly providers?: readonly SupplyProvider[] | undefined;
  readonly accounts?: readonly SupplyAccount[] | undefined;
  readonly agents?: readonly SupplyAgentRef[] | undefined;
  readonly offerings?: readonly SupplyOffering[] | undefined;
  readonly toolOfferings?: readonly SupplyOffering[] | undefined;
  readonly offeringsPaging?: OfferingsServerPaging | undefined;
  readonly grants?: readonly RelaceGrantSummary[] | undefined;
  readonly customEndpoints?: readonly CustomEndpointSummary[] | undefined;
  readonly feedback?: SupplyFeedback | null | undefined;
  readonly busy?: boolean | undefined;
  readonly mutationsLocked?: boolean | undefined;
  readonly pageSize?: number | undefined;
  readonly onSubmitAccount?:
    | ((providerKey: string, fields: Readonly<Record<string, string>>) => void)
    | undefined;
  readonly onSaveServingHostPin?:
    | ((offeringId: string, offeringRevision: number, pin: ServingHostPinInput) => void)
    | undefined;
  readonly onIssueRelaceGrant?: ((draft: RelaceGrantDraft) => void) | undefined;
  readonly onRevokeRelaceGrant?: ((grantId: string) => void) | undefined;
  readonly onSaveCustomEndpoint?: ((draft: CustomEndpointDraft) => void) | undefined;
  readonly onCreateAgent?:
    | ((defaultOfferingKey: string, shortlistKeys: readonly string[]) => void)
    | undefined;
}

function AddAccountSearchSection({
  providers,
  disabled = false,
  onSubmitAccount,
}: {
  readonly providers: readonly SupplyProvider[];
  readonly disabled?: boolean | undefined;
  readonly onSubmitAccount?: SupplySetupPanelProps["onSubmitAccount"];
}) {
  const [query, setQuery] = useState("");
  const [selectedKey, setSelectedKey] = useState<string>(providers[0]?.providerKey ?? "openrouter");
  const [fieldValues, setFieldValues] = useState<Record<string, string>>({});
  const [showDiagnostics, setShowDiagnostics] = useState(false);
  const matches = useMemo(() => searchAddAccountCatalog(query, providers), [query, providers]);
  const selected = matches.find((p) => p.providerKey === selectedKey) ?? matches[0];
  const requiredComplete =
    selected !== undefined &&
    selected.schemaFields.every(
      (field) => !field.required || (fieldValues[field.key] ?? "").trim().length > 0,
    );

  return (
    <Stack spacing={1} data-supply-add-account>
      <Typography variant="subtitle2">Add account</Typography>
      <Typography variant="caption" color="text.secondary">
        Search Official Providers, Provider Presets, and Custom Endpoint together.
      </Typography>
      <TextField
        size="small"
        label="Search Model or Provider"
        placeholder="e.g. DeepSeek, OpenRouter, Relace, Custom Endpoint"
        value={query}
        onChange={(e) => setQuery(e.target.value)}
      />
      <Stack direction="row" flexWrap="wrap" gap={0.75}>
        {matches.map((entry) => (
          <Chip
            key={entry.providerKey}
            size="small"
            clickable
            color={selected?.providerKey === entry.providerKey ? "primary" : "default"}
            label={`${entry.label} · ${entry.sourceKind}`}
            onClick={() => {
              setSelectedKey(entry.providerKey);
              setFieldValues({});
            }}
          />
        ))}
      </Stack>
      {selected && (
        <Box
          sx={{ p: 1, border: 1, borderColor: "divider", borderRadius: 1 }}
          data-supply-selected-provider={selected.providerKey}
        >
          <Stack spacing={0.75}>
            <Typography variant="body2" fontWeight={600}>
              {selected.label}
            </Typography>
            {onSubmitAccount ? (
              <>
                {selected.schemaFields.map((field) => (
                  <TextField
                    key={field.key}
                    size="small"
                    type={field.secret ? "password" : "text"}
                    label={field.label}
                    placeholder={field.placeholder}
                    helperText={field.helpText}
                    required={field.required}
                    disabled={disabled}
                    value={fieldValues[field.key] ?? ""}
                    onChange={(e) =>
                      setFieldValues((prev) => ({ ...prev, [field.key]: e.target.value }))
                    }
                  />
                ))}
                <Button
                  size="small"
                  variant="outlined"
                  disabled={disabled || !requiredComplete}
                  onClick={() => onSubmitAccount(selected.providerKey, fieldValues)}
                >
                  Save account
                </Button>
              </>
            ) : (
              <Typography variant="caption" color="text.secondary" data-supply-readonly-notice>
                Required fields: {selected.schemaFields.map((f) => f.label).join(", ")}. Connect
                account enrollment controls to submit credentials.
              </Typography>
            )}
            <Button size="small" variant="text" onClick={() => setShowDiagnostics((v) => !v)}>
              {showDiagnostics ? "Hide setup & diagnostics" : "Show setup & diagnostics"}
            </Button>
            {showDiagnostics && (
              <Typography variant="caption" color="text.secondary" data-supply-diagnostics>
                Protocol: {selected.diagnostics.protocol} · Digest:{" "}
                {selected.diagnostics.descriptorDigest}
              </Typography>
            )}
          </Stack>
        </Box>
      )}
    </Stack>
  );
}

function OfferingsPagingBar({
  offeringsPaging,
  paged,
  disabled,
  onPrevLocal,
  onNextLocal,
}: {
  readonly offeringsPaging?: OfferingsServerPaging | undefined;
  readonly paged: { readonly page: number; readonly pageCount: number; readonly total: number };
  readonly disabled: boolean;
  readonly onPrevLocal: () => void;
  readonly onNextLocal: () => void;
}) {
  return (
    <Stack
      direction="row"
      alignItems="center"
      justifyContent="space-between"
      data-supply-offerings-paging
    >
      <Typography variant="caption" color="text.secondary">
        {offeringsPaging
          ? `Catalog page ${offeringsPaging.page} (${paged.total} shown${offeringsPaging.hasNext ? " · more available" : " · end of catalog"})`
          : `Page ${paged.page} of ${paged.pageCount} (${paged.total} agentic Offerings)`}
      </Typography>
      <Stack direction="row" spacing={1}>
        {offeringsPaging ? (
          <>
            <Button
              size="small"
              disabled={disabled || Boolean(offeringsPaging.loading) || !offeringsPaging.hasPrev}
              onClick={offeringsPaging.onPrev}
            >
              Previous
            </Button>
            <Button
              size="small"
              disabled={disabled || Boolean(offeringsPaging.loading) || !offeringsPaging.hasNext}
              onClick={offeringsPaging.onNext}
            >
              Next
            </Button>
          </>
        ) : (
          <>
            <Button size="small" disabled={paged.page <= 1} onClick={onPrevLocal}>
              Previous
            </Button>
            <Button size="small" disabled={paged.page >= paged.pageCount} onClick={onNextLocal}>
              Next
            </Button>
          </>
        )}
      </Stack>
    </Stack>
  );
}

function ShortlistAndServingHostSection({
  offerings,
  pageSize,
  offeringsPaging,
  disabled = false,
  onSaveServingHostPin,
  onCreateAgent,
}: {
  readonly offerings: readonly SupplyOffering[];
  readonly pageSize: number;
  readonly offeringsPaging?: OfferingsServerPaging | undefined;
  readonly disabled?: boolean | undefined;
  readonly onSaveServingHostPin?: SupplySetupPanelProps["onSaveServingHostPin"];
  readonly onCreateAgent?: SupplySetupPanelProps["onCreateAgent"];
}) {
  const [query, setQuery] = useState("");
  const [page, setPage] = useState(1);
  const [shortlist, setShortlist] = useState<string[]>([]);
  const [defaultKey, setDefaultKey] = useState<string | null>(null);

  const effectivePageSize = offeringsPaging ? Math.max(pageSize, offerings.length, 1) : pageSize;
  const paged = useMemo(
    () =>
      filterAndPageOfferings(offerings, {
        query,
        surface: "primary",
        page: offeringsPaging ? 1 : page,
        pageSize: effectivePageSize,
      }),
    [offerings, query, offeringsPaging, page, effectivePageSize],
  );
  const selectedOfferings = useMemo(
    () => offerings.filter((o) => shortlist.includes(`${o.offeringId}@${o.offeringRevision}`)),
    [offerings, shortlist],
  );
  const quickCreateAllowed = canOfferQuickCreateAgent(selectedOfferings, defaultKey);
  const activeOpenRouter = paged.items.find((o) => o.providerKey === "openrouter");

  const toggleShortlist = (key: string) => {
    setShortlist((prev) => (prev.includes(key) ? prev.filter((k) => k !== key) : [...prev, key]));
  };

  return (
    <Stack spacing={1} data-supply-offerings>
      <Typography variant="subtitle2">Offering shortlist & Serving Host controls</Typography>
      <Typography variant="caption" color="text.secondary">
        Select individual agentic Offerings. Non-agentic tools stay under Skills & MCP.
      </Typography>
      <TextField
        size="small"
        label="Filter agentic Offerings"
        value={query}
        onChange={(e) => {
          setQuery(e.target.value);
          setPage(1);
        }}
      />
      {paged.items.map((item) => {
        const key = `${item.offeringId}@${item.offeringRevision}`;
        const fenced = isFencedManualOnlyOffering(item);
        const label = formatSupplyLabel({
          modelName: item.modelName,
          makerKey: item.makerKey,
          providerKey: item.providerKey,
          providerLabel: item.providerLabel,
          runtimeLabel: item.runtimeLabel,
        });
        return (
          <Stack
            key={key}
            direction="row"
            alignItems="center"
            justifyContent="space-between"
            spacing={1}
            sx={{ py: 0.5, borderBottom: 1, borderColor: "divider" }}
          >
            <Box>
              <Typography variant="body2">{label}</Typography>
              <Typography variant="caption" color="text.secondary">
                {item.remoteId} · rev {item.offeringRevision} · {item.dataPolicy.toUpperCase()}
                {fenced ? " · Manual per-use only (fenced)" : ""}
              </Typography>
            </Box>
            <Stack direction="row" spacing={0.5}>
              <Button
                size="small"
                variant={shortlist.includes(key) ? "contained" : "outlined"}
                onClick={() => toggleShortlist(key)}
              >
                {shortlist.includes(key) ? "Shortlisted" : "Select"}
              </Button>
              {!fenced && shortlist.includes(key) && (
                <Button
                  size="small"
                  variant={defaultKey === key ? "contained" : "text"}
                  onClick={() => setDefaultKey(key)}
                >
                  {defaultKey === key ? "Default" : "Set default"}
                </Button>
              )}
            </Stack>
          </Stack>
        );
      })}
      <OfferingsPagingBar
        offeringsPaging={offeringsPaging}
        paged={paged}
        disabled={disabled}
        onPrevLocal={() => setPage((p) => p - 1)}
        onNextLocal={() => setPage((p) => p + 1)}
      />
      {quickCreateAllowed && defaultKey && onCreateAgent && (
        <Button
          size="small"
          variant="contained"
          disabled={disabled}
          onClick={() => onCreateAgent(defaultKey, shortlist)}
        >
          Create Agent from default
        </Button>
      )}
      {activeOpenRouter && (
        <ServingHostPinBox
          key={`${activeOpenRouter.offeringId}@${activeOpenRouter.offeringRevision}`}
          offering={activeOpenRouter}
          disabled={disabled}
          onSaveServingHostPin={onSaveServingHostPin}
        />
      )}
    </Stack>
  );
}

/**
 * Pure Layer 3 Settings view covering the 4-layer Model Supply setup:
 * unified Add Account search, paged Offering shortlists, OpenRouter Serving Host
 * and ZDR pins, Relace capped specialized tool grants, and Tier 3 Custom Endpoints.
 */
export function SupplySetupPanel({
  providers = BUILTIN_ADD_ACCOUNT_CATALOG,
  accounts = [],
  agents = [],
  offerings = [],
  toolOfferings: explicitToolOfferings,
  offeringsPaging,
  grants = [],
  customEndpoints = [],
  feedback = null,
  busy = false,
  mutationsLocked = false,
  pageSize = 20,
  onSubmitAccount,
  onSaveServingHostPin,
  onIssueRelaceGrant,
  onRevokeRelaceGrant,
  onSaveCustomEndpoint,
  onCreateAgent,
}: SupplySetupPanelProps) {
  const controlsDisabled = Boolean(busy || mutationsLocked);
  const toolOfferings = useMemo(
    () =>
      explicitToolOfferings ??
      filterAndPageOfferings(offerings, { surface: "tools", page: 1, pageSize: 100 }).items,
    [explicitToolOfferings, offerings],
  );
  return (
    <Stack spacing={2} data-supply-setup-panel>
      {busy && (
        <Typography variant="caption" color="text.secondary" data-supply-busy>
          Saving model supply changes…
        </Typography>
      )}
      {feedback && (
        <Typography
          variant="caption"
          color={feedback.tone === "error" ? "error" : "success.main"}
          data-supply-feedback={feedback.tone}
        >
          {feedback.message}
        </Typography>
      )}
      {accounts.length > 0 && (
        <Stack spacing={0.5} data-supply-accounts-summary>
          <Typography variant="subtitle2">Configured Accounts</Typography>
          {accounts.map((account) => (
            <Typography key={account.accountId} variant="caption" color="text.secondary">
              {account.label} · {account.providerKey} · {account.identityLabel} ·{" "}
              {account.billingMode === "subscription" ? "Subscription" : "Paid API"}
            </Typography>
          ))}
        </Stack>
      )}
      <AddAccountSearchSection
        providers={providers}
        disabled={controlsDisabled}
        onSubmitAccount={onSubmitAccount}
      />
      {(offerings.length > 0 || offeringsPaging) && (
        <ShortlistAndServingHostSection
          offerings={offerings}
          pageSize={pageSize}
          offeringsPaging={offeringsPaging}
          disabled={controlsDisabled}
          onSaveServingHostPin={onSaveServingHostPin}
          onCreateAgent={onCreateAgent}
        />
      )}
      <RelaceGrantsSection
        accounts={accounts}
        agents={agents}
        grants={grants}
        toolOfferings={toolOfferings}
        disabled={controlsDisabled}
        onIssueRelaceGrant={onIssueRelaceGrant}
        onRevokeRelaceGrant={onRevokeRelaceGrant}
      />
      <CustomEndpointSection
        customEndpoints={customEndpoints}
        disabled={controlsDisabled}
        onSaveCustomEndpoint={onSaveCustomEndpoint}
      />
    </Stack>
  );
}
