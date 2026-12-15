import {
  Box,
  Button,
  Checkbox,
  Chip,
  FormControlLabel,
  MenuItem,
  Select,
  Stack,
  TextField,
  Typography,
} from "@mui/material";
import { useMemo, useState } from "react";
import {
  BUILTIN_ADD_ACCOUNT_CATALOG,
  canOfferQuickCreateAgent,
  filterAndPageOfferings,
  formatSupplyLabel,
  isFencedManualOnlyOffering,
  searchAddAccountCatalog,
  validateCustomEndpointDraft,
  validateRelaceGrantDraft,
  validateServingHostPin,
  type CustomEndpointDraft,
  type CustomEndpointProtocol,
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
import { formatUsdMicros } from "./passiveSpendModel";

export interface SupplySetupPanelProps {
  readonly providers?: readonly SupplyProvider[] | undefined;
  readonly accounts?: readonly SupplyAccount[] | undefined;
  readonly agents?: readonly SupplyAgentRef[] | undefined;
  readonly offerings?: readonly SupplyOffering[] | undefined;
  readonly grants?: readonly RelaceGrantSummary[] | undefined;
  readonly customEndpoints?: readonly CustomEndpointSummary[] | undefined;
  readonly feedback?: SupplyFeedback | null | undefined;
  readonly busy?: boolean | undefined;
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

const CUSTOM_PROTOCOLS: readonly {
  readonly value: CustomEndpointProtocol;
  readonly label: string;
}[] = [
  { value: "openai_chat", label: "OpenAI Chat" },
  { value: "openai_responses", label: "OpenAI Responses" },
  { value: "anthropic_messages", label: "Anthropic Messages" },
];

function AddAccountSearchSection({
  providers,
  onSubmitAccount,
}: {
  readonly providers: readonly SupplyProvider[];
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
                    value={fieldValues[field.key] ?? ""}
                    onChange={(e) =>
                      setFieldValues((prev) => ({ ...prev, [field.key]: e.target.value }))
                    }
                  />
                ))}
                <Button
                  size="small"
                  variant="outlined"
                  disabled={!requiredComplete}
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

function ServingHostPinBox({
  offering,
  onSaveServingHostPin,
}: {
  readonly offering: SupplyOffering;
  readonly onSaveServingHostPin?: SupplySetupPanelProps["onSaveServingHostPin"];
}) {
  const [pinnedHostsText, setPinnedHostsText] = useState("");
  const [requireZdr, setRequireZdr] = useState(false);
  const [allowFallbacks, setAllowFallbacks] = useState(false);

  const pinInput: ServingHostPinInput = {
    pinnedHosts: pinnedHostsText
      .split(",")
      .map((s) => s.trim())
      .filter(Boolean),
    allowFallbacks,
    requireZdr,
    dataCollectionDeny: requireZdr,
  };
  const pinValidation = validateServingHostPin(offering, pinInput);

  return (
    <Box
      sx={{ p: 1, border: 1, borderColor: "divider", borderRadius: 1 }}
      data-openrouter-serving-host
    >
      <Stack spacing={0.75}>
        <Typography variant="body2" fontWeight={600}>
          OpenRouter Serving Host & ZDR pin ({offering.modelName})
        </Typography>
        {onSaveServingHostPin ? (
          <>
            <TextField
              size="small"
              label="Pinned Serving Hosts (comma-separated)"
              placeholder={offering.servingHosts.join(", ")}
              value={pinnedHostsText}
              onChange={(e) => setPinnedHostsText(e.target.value)}
            />
            <FormControlLabel
              control={
                <Checkbox
                  size="small"
                  checked={requireZdr}
                  onChange={(e) => setRequireZdr(e.target.checked)}
                />
              }
              label="Require Zero Data Retention (ZDR)"
            />
            <FormControlLabel
              control={
                <Checkbox
                  size="small"
                  checked={allowFallbacks}
                  onChange={(e) => setAllowFallbacks(e.target.checked)}
                />
              }
              label="Allow Serving Host fallback (refused when pinned)"
            />
            {pinValidation.errors.map((err) => (
              <Typography key={err} variant="caption" color="error">
                {err}
              </Typography>
            ))}
            <Button
              size="small"
              variant="outlined"
              disabled={!pinValidation.ok}
              onClick={() =>
                onSaveServingHostPin(offering.offeringId, offering.offeringRevision, pinInput)
              }
            >
              Save Serving Host pin
            </Button>
          </>
        ) : (
          <Typography variant="caption" color="text.secondary" data-supply-readonly-notice>
            Available Serving Hosts: {offering.servingHosts.join(", ") || "None declared"} · ZDR:{" "}
            {offering.zdrSupported ? "supported" : "unavailable"}
          </Typography>
        )}
      </Stack>
    </Box>
  );
}

function ShortlistAndServingHostSection({
  offerings,
  pageSize,
  onSaveServingHostPin,
  onCreateAgent,
}: {
  readonly offerings: readonly SupplyOffering[];
  readonly pageSize: number;
  readonly onSaveServingHostPin?: SupplySetupPanelProps["onSaveServingHostPin"];
  readonly onCreateAgent?: SupplySetupPanelProps["onCreateAgent"];
}) {
  const [query, setQuery] = useState("");
  const [page, setPage] = useState(1);
  const [shortlist, setShortlist] = useState<string[]>([]);
  const [defaultKey, setDefaultKey] = useState<string | null>(null);

  const paged = useMemo(
    () => filterAndPageOfferings(offerings, { query, surface: "primary", page, pageSize }),
    [offerings, query, page, pageSize],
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
      <Stack direction="row" alignItems="center" justifyContent="space-between">
        <Typography variant="caption" color="text.secondary">
          Page {paged.page} of {paged.pageCount} ({paged.total} agentic Offerings)
        </Typography>
        <Stack direction="row" spacing={1}>
          <Button size="small" disabled={paged.page <= 1} onClick={() => setPage((p) => p - 1)}>
            Previous
          </Button>
          <Button
            size="small"
            disabled={paged.page >= paged.pageCount}
            onClick={() => setPage((p) => p + 1)}
          >
            Next
          </Button>
        </Stack>
      </Stack>
      {quickCreateAllowed && defaultKey && onCreateAgent && (
        <Button
          size="small"
          variant="contained"
          onClick={() => onCreateAgent(defaultKey, shortlist)}
        >
          Create Agent from default
        </Button>
      )}
      {activeOpenRouter && (
        <ServingHostPinBox
          offering={activeOpenRouter}
          onSaveServingHostPin={onSaveServingHostPin}
        />
      )}
    </Stack>
  );
}

function RelaceGrantsSection({
  agents,
  grants,
  toolOfferings,
  onIssueRelaceGrant,
  onRevokeRelaceGrant,
}: {
  readonly agents: readonly SupplyAgentRef[];
  readonly grants: readonly RelaceGrantSummary[];
  readonly toolOfferings: readonly SupplyOffering[];
  readonly onIssueRelaceGrant?: SupplySetupPanelProps["onIssueRelaceGrant"];
  readonly onRevokeRelaceGrant?: SupplySetupPanelProps["onRevokeRelaceGrant"];
}) {
  const [task, setTask] = useState<"apply" | "embed">("apply");
  const [selectedAgentId, setSelectedAgentId] = useState(agents[0]?.agentId ?? "");
  const [capUsd, setCapUsd] = useState("2.00");
  const [expiryHours, setExpiryHours] = useState(24);
  const [ownerConfirmed, setOwnerConfirmed] = useState(false);

  const selectedAgent = agents.find((a) => a.agentId === selectedAgentId) ?? agents[0];
  const matchingOffering = toolOfferings.find((o) => o.task === task);
  const draft: RelaceGrantDraft = {
    task,
    agentId: selectedAgent?.agentId ?? "",
    agentRevision: selectedAgent?.currentRevision ?? 0,
    offeringId: matchingOffering?.offeringId ?? "",
    offeringRevision: matchingOffering?.offeringRevision ?? 0,
    capUsd,
    expiryHours,
    ownerConfirmed,
  };
  const validation = validateRelaceGrantDraft(draft);

  return (
    <Stack spacing={1} data-relace-grants>
      <Typography variant="subtitle2">Relace capped specialized tool grants</Typography>
      <Typography variant="caption" color="text.secondary">
        Paid API agent-initiated use remains off by default. Bind Fast Apply and Embed separately
        with a finite USD cap.
      </Typography>
      {grants.map((grant) => (
        <Stack
          key={grant.grantId}
          direction="row"
          alignItems="center"
          justifyContent="space-between"
          sx={{ py: 0.5, borderBottom: 1, borderColor: "divider" }}
        >
          <Box>
            <Typography variant="body2">
              {grant.task === "apply" ? "Fast Apply" : "Embed"} · {grant.toolId} rev{" "}
              {grant.toolRevision}
            </Typography>
            <Typography variant="caption" color="text.secondary">
              Cap {formatUsdMicros(grant.capUsdMicros)} · Spent{" "}
              {formatUsdMicros(grant.spentUsdMicros)} · Held {formatUsdMicros(grant.heldUsdMicros)}
              {grant.revoked ? " · Revoked" : ""}
            </Typography>
          </Box>
          {!grant.revoked && onRevokeRelaceGrant && (
            <Button size="small" color="warning" onClick={() => onRevokeRelaceGrant(grant.grantId)}>
              Revoke
            </Button>
          )}
        </Stack>
      ))}
      {onIssueRelaceGrant ? (
        <>
          <Stack direction="row" spacing={1}>
            <Select
              size="small"
              value={task}
              onChange={(e) => setTask(e.target.value as "apply" | "embed")}
            >
              <MenuItem value="apply">Relace Fast Apply</MenuItem>
              <MenuItem value="embed">Relace Embed</MenuItem>
            </Select>
            <Select
              size="small"
              displayEmpty
              value={selectedAgent?.agentId ?? ""}
              onChange={(e) => setSelectedAgentId(e.target.value)}
            >
              {agents.length === 0 ? (
                <MenuItem value="" disabled>
                  No pinned Agent available
                </MenuItem>
              ) : (
                agents.map((agent) => (
                  <MenuItem key={agent.agentId} value={agent.agentId}>
                    {agent.label} (rev {agent.currentRevision})
                  </MenuItem>
                ))
              )}
            </Select>
            <TextField
              size="small"
              label="Cap (USD)"
              value={capUsd}
              onChange={(e) => setCapUsd(e.target.value)}
            />
            <TextField
              size="small"
              type="number"
              label="Expiry (hours)"
              value={expiryHours}
              onChange={(e) => setExpiryHours(Number(e.target.value))}
            />
          </Stack>
          <FormControlLabel
            control={
              <Checkbox
                size="small"
                checked={ownerConfirmed}
                onChange={(e) => setOwnerConfirmed(e.target.checked)}
              />
            }
            label="Confirm person-only revocable grant for this specialized task only"
          />
          {validation.errors.map((err) => (
            <Typography key={err} variant="caption" color="error">
              {err}
            </Typography>
          ))}
          <Button
            size="small"
            variant="outlined"
            disabled={!validation.ok || !selectedAgent || selectedAgent.currentRevision <= 0}
            onClick={() => onIssueRelaceGrant(draft)}
          >
            Issue specialized grant
          </Button>
        </>
      ) : (
        <Typography variant="caption" color="text.secondary" data-supply-readonly-notice>
          Grant issuance controls are read-only until connected to a live controller.
        </Typography>
      )}
    </Stack>
  );
}

function CustomEndpointSection({
  customEndpoints = [],
  onSaveCustomEndpoint,
}: {
  readonly customEndpoints?: readonly CustomEndpointSummary[] | undefined;
  readonly onSaveCustomEndpoint?: SupplySetupPanelProps["onSaveCustomEndpoint"];
}) {
  const [providerKey, setProviderKey] = useState("custom-lab");
  const [label, setLabel] = useState("Custom Endpoint");
  const [baseUrl, setBaseUrl] = useState("");
  const [protocol, setProtocol] = useState<CustomEndpointProtocol>("openai_chat");
  const [apiKey, setApiKey] = useState("");
  const [modelsText, setModelsText] = useState("");
  const [ownerConfirmedOriginChange, setOwnerConfirmedOriginChange] = useState(false);

  const existingEndpoint = customEndpoints.find((ep) => ep.providerKey === providerKey.trim());
  const previousOrigin = existingEndpoint?.origin;

  const draft: CustomEndpointDraft = {
    providerKey,
    label,
    baseUrl,
    protocol,
    apiKey,
    modelsText,
    previousOrigin,
    ownerConfirmedOriginChange,
    freshKeyProvided: apiKey.trim().length > 0,
  };
  const validation = validateCustomEndpointDraft(draft);

  return (
    <Stack spacing={1} data-custom-endpoint>
      <Typography variant="subtitle2">Custom Endpoint (Tier 3)</Typography>
      <Typography variant="caption" color="text.secondary">
        Owner-only HTTPS endpoint with static models. Floor overrides and reserved destinations are
        rejected.
      </Typography>
      {customEndpoints.length > 0 && (
        <Stack spacing={0.5} data-custom-endpoints-list>
          {customEndpoints.map((ep) => (
            <Typography
              key={`${ep.providerKey}@${ep.revision}`}
              variant="caption"
              color="text.secondary"
            >
              {ep.label} ({ep.providerKey} rev {ep.revision}) · {ep.origin}
              {ep.path} · key gen {ep.credentialGeneration} · {ep.models.join(", ")}
            </Typography>
          ))}
        </Stack>
      )}
      {onSaveCustomEndpoint ? (
        <>
          <Stack direction="row" spacing={1}>
            <TextField
              size="small"
              label="Provider key"
              value={providerKey}
              onChange={(e) => setProviderKey(e.target.value)}
            />
            <TextField
              size="small"
              label="Label"
              value={label}
              onChange={(e) => setLabel(e.target.value)}
            />
            <Select
              size="small"
              value={protocol}
              onChange={(e) => setProtocol(e.target.value as CustomEndpointProtocol)}
            >
              {CUSTOM_PROTOCOLS.map((p) => (
                <MenuItem key={p.value} value={p.value}>
                  {p.label}
                </MenuItem>
              ))}
            </Select>
          </Stack>
          <TextField
            size="small"
            label="Base URL"
            placeholder="https://llm.example.org/v1/chat/completions"
            value={baseUrl}
            onChange={(e) => setBaseUrl(e.target.value)}
          />
          <TextField
            size="small"
            type="password"
            label="Vault API key"
            value={apiKey}
            onChange={(e) => setApiKey(e.target.value)}
          />
          <TextField
            size="small"
            label="Static model IDs (comma-separated)"
            placeholder="model-a, model-b"
            value={modelsText}
            onChange={(e) => setModelsText(e.target.value)}
          />
          {validation.warnings.map((w) => (
            <Typography key={w} variant="caption" color="warning.main">
              {w}
            </Typography>
          ))}
          {previousOrigin && (
            <FormControlLabel
              control={
                <Checkbox
                  size="small"
                  checked={ownerConfirmedOriginChange}
                  onChange={(e) => setOwnerConfirmedOriginChange(e.target.checked)}
                />
              }
              label="Confirm endpoint origin change with fresh credential binding"
            />
          )}
          {validation.errors.map((err) => (
            <Typography key={err} variant="caption" color="error">
              {err}
            </Typography>
          ))}
          <Button
            size="small"
            variant="outlined"
            disabled={!validation.ok}
            onClick={() => onSaveCustomEndpoint(draft)}
          >
            Save Custom Endpoint
          </Button>
        </>
      ) : (
        <Typography variant="caption" color="text.secondary" data-supply-readonly-notice>
          Custom Endpoint registration is read-only until connected to a live controller.
        </Typography>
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
  grants = [],
  customEndpoints = [],
  feedback = null,
  busy = false,
  pageSize = 20,
  onSubmitAccount,
  onSaveServingHostPin,
  onIssueRelaceGrant,
  onRevokeRelaceGrant,
  onSaveCustomEndpoint,
  onCreateAgent,
}: SupplySetupPanelProps) {
  const toolOfferings = useMemo(
    () => filterAndPageOfferings(offerings, { surface: "tools", page: 1, pageSize: 100 }).items,
    [offerings],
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
      <AddAccountSearchSection providers={providers} onSubmitAccount={onSubmitAccount} />
      {offerings.length > 0 && (
        <ShortlistAndServingHostSection
          offerings={offerings}
          pageSize={pageSize}
          onSaveServingHostPin={onSaveServingHostPin}
          onCreateAgent={onCreateAgent}
        />
      )}
      <RelaceGrantsSection
        agents={agents}
        grants={grants}
        toolOfferings={toolOfferings}
        onIssueRelaceGrant={onIssueRelaceGrant}
        onRevokeRelaceGrant={onRevokeRelaceGrant}
      />
      <CustomEndpointSection
        customEndpoints={customEndpoints}
        onSaveCustomEndpoint={onSaveCustomEndpoint}
      />
    </Stack>
  );
}
