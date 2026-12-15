import {
  Box,
  Button,
  Checkbox,
  FormControlLabel,
  MenuItem,
  Select,
  Stack,
  TextField,
  Typography,
} from "@mui/material";
import { useState } from "react";
import { formatUsdMicros } from "./passiveSpendModel";
import {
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
  type SupplyOffering,
} from "./supplyModel";

const CUSTOM_PROTOCOLS: readonly {
  readonly value: CustomEndpointProtocol;
  readonly label: string;
}[] = [
  { value: "openai_chat", label: "OpenAI Chat" },
  { value: "openai_responses", label: "OpenAI Responses" },
  { value: "anthropic_messages", label: "Anthropic Messages" },
];

function formatActivePinSummary(pin: ServingHostPinInput): string {
  const parts: string[] = [];
  if (pin.pinnedHosts.length > 0) {
    parts.push(`Hosts: ${pin.pinnedHosts.join(", ")}`);
  }
  if (pin.requireZdr) parts.push("ZDR required");
  if (pin.dataCollectionDeny) parts.push("Data collection denied");
  if (!pin.allowFallbacks) parts.push("Fallbacks disabled");
  return parts.join(" · ");
}

export const CLEAR_SERVING_HOST_PIN: ServingHostPinInput = {
  pinnedHosts: [],
  allowFallbacks: false,
  requireZdr: false,
  dataCollectionDeny: false,
};

export function buildServingHostPinInput(state: {
  readonly pinnedHostsText: string;
  readonly allowFallbacks: boolean;
  readonly requireZdr: boolean;
  readonly dataCollectionDeny: boolean;
}): ServingHostPinInput {
  return {
    pinnedHosts: state.pinnedHostsText
      .split(",")
      .map((s) => s.trim())
      .filter(Boolean),
    allowFallbacks: state.allowFallbacks,
    requireZdr: state.requireZdr,
    dataCollectionDeny: state.requireZdr ? true : state.dataCollectionDeny,
  };
}

export function ServingHostPinBox({
  offering,
  disabled = false,
  onSaveServingHostPin,
}: {
  readonly offering: SupplyOffering;
  readonly disabled?: boolean | undefined;
  readonly onSaveServingHostPin?:
    | ((offeringId: string, offeringRevision: number, pin: ServingHostPinInput) => void)
    | undefined;
}) {
  const savedPin = offering.servingHostPin;
  const [pinnedHostsText, setPinnedHostsText] = useState(savedPin?.pinnedHosts.join(", ") ?? "");
  const [requireZdr, setRequireZdr] = useState(savedPin?.requireZdr ?? false);
  const [dataCollectionDeny, setDataCollectionDeny] = useState(
    savedPin?.dataCollectionDeny ?? false,
  );
  const [allowFallbacks, setAllowFallbacks] = useState(savedPin?.allowFallbacks ?? false);

  const pinInput = buildServingHostPinInput({
    pinnedHostsText,
    allowFallbacks,
    requireZdr,
    dataCollectionDeny,
  });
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
        {savedPin && (
          <Typography variant="caption" color="primary.main" data-saved-serving-host-pin>
            Active pin (rev {offering.offeringRevision}): {formatActivePinSummary(savedPin)}
          </Typography>
        )}
        {onSaveServingHostPin ? (
          <>
            <TextField
              size="small"
              label="Pinned Serving Hosts (comma-separated)"
              placeholder={offering.servingHosts.join(", ")}
              value={pinnedHostsText}
              disabled={disabled}
              onChange={(e) => setPinnedHostsText(e.target.value)}
            />
            <FormControlLabel
              control={
                <Checkbox
                  size="small"
                  checked={requireZdr}
                  disabled={disabled}
                  onChange={(e) => {
                    const checked = e.target.checked;
                    setRequireZdr(checked);
                    if (!checked && savedPin?.requireZdr) {
                      setDataCollectionDeny(false);
                    }
                  }}
                />
              }
              label="Require Zero Data Retention (ZDR)"
            />
            <FormControlLabel
              control={
                <Checkbox
                  size="small"
                  data-deny-data-collection
                  checked={pinInput.dataCollectionDeny}
                  disabled={disabled || requireZdr}
                  onChange={(e) => setDataCollectionDeny(e.target.checked)}
                />
              }
              label="Deny data collection"
            />
            <FormControlLabel
              control={
                <Checkbox
                  size="small"
                  checked={allowFallbacks}
                  disabled={disabled}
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
            <Stack direction="row" spacing={1}>
              <Button
                size="small"
                variant="outlined"
                disabled={disabled || !pinValidation.ok}
                onClick={() =>
                  onSaveServingHostPin(offering.offeringId, offering.offeringRevision, pinInput)
                }
              >
                Save Serving Host pin
              </Button>
              {savedPin && (
                <Button
                  size="small"
                  variant="text"
                  color="warning"
                  data-clear-serving-host-pin
                  disabled={disabled}
                  onClick={() => {
                    setPinnedHostsText("");
                    setRequireZdr(false);
                    setDataCollectionDeny(false);
                    setAllowFallbacks(false);
                    onSaveServingHostPin(
                      offering.offeringId,
                      offering.offeringRevision,
                      CLEAR_SERVING_HOST_PIN,
                    );
                  }}
                >
                  Clear pin
                </Button>
              )}
            </Stack>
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

function RelaceGrantRows({
  grants,
  accountLabelById,
  disabled,
  onRevokeRelaceGrant,
}: {
  readonly grants: readonly RelaceGrantSummary[];
  readonly accountLabelById: ReadonlyMap<string, string>;
  readonly disabled: boolean;
  readonly onRevokeRelaceGrant?: ((grantId: string) => void) | undefined;
}) {
  return (
    <>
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
              Account: {accountLabelById.get(grant.accountId) ?? grant.accountId} · Cap{" "}
              {formatUsdMicros(grant.capUsdMicros)} · Spent {formatUsdMicros(grant.spentUsdMicros)}{" "}
              · Held {formatUsdMicros(grant.heldUsdMicros)}
              {grant.revoked ? " · Revoked" : ""}
            </Typography>
          </Box>
          {!grant.revoked && onRevokeRelaceGrant && (
            <Button
              size="small"
              color="warning"
              disabled={disabled}
              onClick={() => onRevokeRelaceGrant(grant.grantId)}
            >
              Revoke
            </Button>
          )}
        </Stack>
      ))}
    </>
  );
}

function RelaceGrantSelects({
  task,
  setTask,
  agents,
  selectedAgentId,
  setSelectedAgentId,
  matchingAccounts,
  resolvedAccountId,
  setSelectedAccountId,
  capUsd,
  setCapUsd,
  expiryHours,
  setExpiryHours,
  disabled,
}: {
  readonly task: "apply" | "embed";
  readonly setTask: (v: "apply" | "embed") => void;
  readonly agents: readonly SupplyAgentRef[];
  readonly selectedAgentId: string;
  readonly setSelectedAgentId: (v: string) => void;
  readonly matchingAccounts: readonly SupplyAccount[];
  readonly resolvedAccountId: string;
  readonly setSelectedAccountId: (v: string) => void;
  readonly capUsd: string;
  readonly setCapUsd: (v: string) => void;
  readonly expiryHours: number;
  readonly setExpiryHours: (v: number) => void;
  readonly disabled: boolean;
}) {
  return (
    <Stack direction="row" flexWrap="wrap" gap={1}>
      <Select
        size="small"
        value={task}
        disabled={disabled}
        onChange={(e) => setTask(e.target.value as "apply" | "embed")}
      >
        <MenuItem value="apply">Relace Fast Apply</MenuItem>
        <MenuItem value="embed">Relace Embed</MenuItem>
      </Select>
      <Select
        size="small"
        displayEmpty
        value={selectedAgentId}
        disabled={disabled}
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
      <Select
        size="small"
        displayEmpty
        data-relace-account-select
        value={resolvedAccountId}
        disabled={disabled}
        onChange={(e) => setSelectedAccountId(e.target.value)}
      >
        {matchingAccounts.length === 0 ? (
          <MenuItem value="" disabled>
            No ready billing Account
          </MenuItem>
        ) : (
          [
            ...(matchingAccounts.length > 1
              ? [
                  <MenuItem key="__pick__" value="" disabled>
                    Select billing Account
                  </MenuItem>,
                ]
              : []),
            ...matchingAccounts.map((acct) => (
              <MenuItem key={acct.accountId} value={acct.accountId}>
                {acct.label} ({acct.entitlementId})
              </MenuItem>
            )),
          ]
        )}
      </Select>
      <TextField
        size="small"
        label="Cap (USD)"
        value={capUsd}
        disabled={disabled}
        onChange={(e) => setCapUsd(e.target.value)}
      />
      <TextField
        size="small"
        type="number"
        label="Expiry (hours)"
        value={expiryHours}
        disabled={disabled}
        onChange={(e) => setExpiryHours(Number(e.target.value))}
      />
    </Stack>
  );
}

export function RelaceGrantsSection({
  accounts = [],
  agents,
  grants,
  toolOfferings,
  disabled = false,
  onIssueRelaceGrant,
  onRevokeRelaceGrant,
}: {
  readonly accounts?: readonly SupplyAccount[] | undefined;
  readonly agents: readonly SupplyAgentRef[];
  readonly grants: readonly RelaceGrantSummary[];
  readonly toolOfferings: readonly SupplyOffering[];
  readonly disabled?: boolean | undefined;
  readonly onIssueRelaceGrant?: ((draft: RelaceGrantDraft) => void) | undefined;
  readonly onRevokeRelaceGrant?: ((grantId: string) => void) | undefined;
}) {
  const [task, setTask] = useState<"apply" | "embed">("apply");
  const [selectedAgentId, setSelectedAgentId] = useState(agents[0]?.agentId ?? "");
  const [selectedAccountId, setSelectedAccountId] = useState("");
  const [capUsd, setCapUsd] = useState("2.00");
  const [expiryHours, setExpiryHours] = useState(24);
  const [ownerConfirmed, setOwnerConfirmed] = useState(false);

  const selectedAgent = agents.find((a) => a.agentId === selectedAgentId) ?? agents[0];
  const matchingOffering = toolOfferings.find((o) => o.task === task);
  const matchingAccounts = accounts.filter(
    (a) =>
      a.providerKey === (matchingOffering?.providerKey ?? "relace") &&
      a.ready &&
      a.credentialGeneration > 0 &&
      Boolean(a.entitlementId),
  );
  const resolvedAccountId =
    matchingAccounts.length === 1
      ? (matchingAccounts[0]?.accountId ?? "")
      : matchingAccounts.some((a) => a.accountId === selectedAccountId)
        ? selectedAccountId
        : "";
  const accountLabelById = new Map(accounts.map((a) => [a.accountId, a.label]));
  const multipleAccountsNeedChoice = matchingAccounts.length > 1 && !resolvedAccountId;

  const draft: RelaceGrantDraft = {
    task,
    agentId: selectedAgent?.agentId ?? "",
    agentRevision: selectedAgent?.currentRevision ?? 0,
    offeringId: matchingOffering?.offeringId ?? "",
    offeringRevision: matchingOffering?.offeringRevision ?? 0,
    ...(resolvedAccountId ? { accountId: resolvedAccountId } : {}),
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
      <RelaceGrantRows
        grants={grants}
        accountLabelById={accountLabelById}
        disabled={disabled}
        onRevokeRelaceGrant={onRevokeRelaceGrant}
      />
      {onIssueRelaceGrant ? (
        <>
          <RelaceGrantSelects
            task={task}
            setTask={setTask}
            agents={agents}
            selectedAgentId={selectedAgent?.agentId ?? ""}
            setSelectedAgentId={setSelectedAgentId}
            matchingAccounts={matchingAccounts}
            resolvedAccountId={resolvedAccountId}
            setSelectedAccountId={setSelectedAccountId}
            capUsd={capUsd}
            setCapUsd={setCapUsd}
            expiryHours={expiryHours}
            setExpiryHours={setExpiryHours}
            disabled={disabled}
          />
          <FormControlLabel
            control={
              <Checkbox
                size="small"
                checked={ownerConfirmed}
                disabled={disabled}
                onChange={(e) => setOwnerConfirmed(e.target.checked)}
              />
            }
            label="Confirm person-only revocable grant for this specialized task only"
          />
          {multipleAccountsNeedChoice && (
            <Typography variant="caption" color="error">
              Select a specific billing Account before issuing this grant.
            </Typography>
          )}
          {validation.errors.map((err) => (
            <Typography key={err} variant="caption" color="error">
              {err}
            </Typography>
          ))}
          <Button
            size="small"
            variant="outlined"
            disabled={
              disabled ||
              !validation.ok ||
              multipleAccountsNeedChoice ||
              !selectedAgent ||
              selectedAgent.currentRevision <= 0
            }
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

export function CustomEndpointSection({
  customEndpoints = [],
  disabled = false,
  onSaveCustomEndpoint,
}: {
  readonly customEndpoints?: readonly CustomEndpointSummary[] | undefined;
  readonly disabled?: boolean | undefined;
  readonly onSaveCustomEndpoint?: ((draft: CustomEndpointDraft) => void) | undefined;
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
              disabled={disabled}
              onChange={(e) => setProviderKey(e.target.value)}
            />
            <TextField
              size="small"
              label="Label"
              value={label}
              disabled={disabled}
              onChange={(e) => setLabel(e.target.value)}
            />
            <Select
              size="small"
              value={protocol}
              disabled={disabled}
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
            disabled={disabled}
            onChange={(e) => setBaseUrl(e.target.value)}
          />
          <TextField
            size="small"
            type="password"
            label="Vault API key"
            helperText="Required on every save; changing origin also requires a fresh key and owner confirmation."
            value={apiKey}
            disabled={disabled}
            onChange={(e) => setApiKey(e.target.value)}
          />
          <TextField
            size="small"
            label="Static model IDs (comma-separated)"
            placeholder="model-a, model-b"
            value={modelsText}
            disabled={disabled}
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
                  disabled={disabled}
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
            disabled={disabled || !validation.ok}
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
