import { identityCards } from "./IdentityCards";
import { AgentInitiatedUseToggle } from "./AgentInitiatedUseToggle";
import { Alert, Button, MenuItem, Paper, Stack, TextField, Typography } from "@mui/material";
import type { ReactNode } from "react";
import { AccountControlsPanel } from "./AccountControlsPanel";
import { accountControl } from "./accountControls";
import { BrowserShareSettings } from "./machineBrowser/BrowserShareSettings";
import { LeftBrowsers } from "./machineBrowser/LeftBrowsers";
import { sharedBrowser } from "./machineBrowser/shareRules";
import { ProviderAccountIdentity, providerAccountCardSx } from "./ProviderAccountIdentity";
import { providerSubscriptionEnabled } from "./SessionSubscription";
import { SubscriptionApiKey } from "./SubscriptionApiKey";
import { SubscriptionBrowserActions } from "./SubscriptionBrowserActions";
import { SubscriptionLogins } from "./SubscriptionLogins";
import { SubscriptionRevocation } from "./SubscriptionRevocation";
import { accountDefaults } from "./subscriptionAccounts";
import {
  obsoletePendingSubscription,
  subscriptionRejectionText,
  subscriptionWriteRejected,
  useSubscriptionManagementController,
  validPendingSubscription,
  validSubscriptionLabel,
  validSubscriptionSnapshot,
} from "./useSubscriptionManagementController";

export {
  obsoletePendingSubscription,
  subscriptionRejectionText,
  subscriptionWriteRejected,
  validPendingSubscription,
  validSubscriptionLabel,
  validSubscriptionSnapshot,
};

export interface SubscriptionCards {
  named: { id: string; provider: string; content: ReactNode }[];
  /** Providers with no default (Service) account: named-only Providers and
   * every retired legacy card's Provider. Only their named cards render. */
  namedOnly: string[];
}

/** One account surface; signed Provider UI continues to own credential actions. */
export function SubscriptionManagement({
  renderAccounts,
}: {
  renderAccounts?: (cards: SubscriptionCards) => ReactNode;
} = {}): React.JSX.Element {
  const c = useSubscriptionManagementController();
  const {
    providers,
    snapshot,
    error,
    pending,
    busy,
    journalReady,
    provider,
    setProvider,
    label,
    setLabel,
    adding,
    setAdding,
    load,
    commit,
    save,
  } = c;
  const disabled = busy || Boolean(pending) || !snapshot || !journalReady;
  const named = buildNamedSubscriptionCards(c, disabled);
  return (
    <Stack spacing={1.5}>
      <Stack direction="row" alignItems="center" justifyContent="space-between" spacing={1}>
        <Typography variant="subtitle1" color="text.primary">
          Accounts
        </Typography>
        <Button aria-expanded={adding} onClick={() => setAdding((old) => !old)}>
          {adding ? "Close add account" : "Add account"}
        </Button>
      </Stack>
      {error && (
        <Alert
          severity="warning"
          action={
            <Button
              disabled={busy || (Boolean(pending) && (!snapshot || !journalReady))}
              onClick={() => (pending ? void commit(pending) : void load())}
            >
              Retry
            </Button>
          }
        >
          {error}
        </Alert>
      )}
      {snapshot && (
        <LeftBrowsers
          profiles={snapshot.left_browsers}
          dataset={snapshot.dataset.dataset_id}
          onChange={() => void load()}
        />
      )}
      {adding && (
        <Stack spacing={1}>
          <Stack direction={{ xs: "column", sm: "row" }} spacing={1}>
            <TextField
              select
              label="Provider"
              value={provider}
              onChange={(event) => setProvider(event.target.value)}
              disabled={disabled}
              fullWidth
              size="small"
            >
              {providers.map((entry) => (
                <MenuItem key={entry.provider_id} value={entry.provider_id}>
                  {entry.manifest.display.name}
                </MenuItem>
              ))}
            </TextField>
            <TextField
              label="Account label"
              value={label}
              onChange={(event) => setLabel(event.target.value)}
              disabled={disabled}
              fullWidth
              size="small"
            />
            <Button
              disabled={disabled || !provider || !validSubscriptionLabel(label)}
              onClick={() => save({ type: "create", provider_id: provider, label: label.trim() })}
            >
              Add
            </Button>
          </Stack>
          <Typography variant="caption" color="text.secondary">
            Add an account, then choose a Machine to see its supported sign-in methods.
          </Typography>
        </Stack>
      )}
      {snapshot?.session_admission !== "enabled" && (
        <Typography variant="caption" color="text.secondary">
          Additional accounts support sign-in setup. Creating sessions with them is not enabled yet.
        </Typography>
      )}
      {renderAccounts
        ? renderAccounts({
            named,
            namedOnly: [
              ...(snapshot?.named_only_providers ?? []),
              ...(snapshot?.retired_default_providers ?? []),
            ],
          })
        : named.map((card) => card.content)}
      <BrowserShareSettings snapshot={snapshot} disabled={disabled} save={save} />
    </Stack>
  );
}

type SubscriptionMgmtController = ReturnType<typeof useSubscriptionManagementController>;

function buildNamedSubscriptionCards(
  c: SubscriptionMgmtController,
  disabled: boolean,
): SubscriptionCards["named"] {
  const { providers, snapshot, editing, setEditing, native, owner, load } = c;
  const named: SubscriptionCards["named"] =
    snapshot?.registry.accounts
      .filter((account) => !snapshot.revoked_accounts?.includes(account.id))
      .map((account) => {
        const entry = providers.find((entry) => entry.provider_id === account.provider_id);
        const control = accountControl(snapshot, account.id);
        const namedOnly = snapshot.named_only_providers?.includes(account.provider_id) === true;
        const providerLabel = entry?.manifest.display.name ?? account.provider_id;
        return {
          id: account.id,
          provider: account.provider_id,
          content: (
            <Paper
              key={`${owner}:${snapshot.dataset.dataset_id}:${account.id}`}
              variant="outlined"
              sx={providerAccountCardSx}
              data-subscription-account={account.id}
            >
              <Stack spacing={1}>
                <ProviderAccountIdentity
                  manifests={entry ? [entry.manifest] : []}
                  title={namedOnly ? `${providerLabel} · ${account.label}` : account.label}
                  summary={`${providerLabel}${snapshot.registry.defaults[account.provider_id] === account.id ? " · Default" : ""}${account.revoking ? " · Removal requested" : !account.enabled ? " · Disabled" : ""}`}
                  actions={
                    <Button
                      size="small"
                      aria-expanded={editing.includes(account.id)}
                      onClick={() =>
                        setEditing((old) =>
                          old.includes(account.id)
                            ? old.filter((id) => id !== account.id)
                            : [...old, account.id],
                        )
                      }
                    >
                      {editing.includes(account.id) ? "Done" : "Manage"}
                    </Button>
                  }
                >
                  {owner &&
                    (snapshot.portable_providers?.includes(account.provider_id) ? (
                      <SubscriptionApiKey
                        account={account.id}
                        credential={snapshot.portable_credentials?.find(
                          (item) => item.account_id === account.id,
                        )}
                        method={entry?.manifest.authentication.methods.find(
                          (method) => method.flow === "secret_input",
                        )}
                        expanded={editing.includes(account.id)}
                        disabled={disabled || !account.enabled || Boolean(account.revoking)}
                        onChange={() => void load()}
                      />
                    ) : (
                      <SubscriptionLogins
                        scope={{
                          owner,
                          dataset: snapshot.dataset.dataset_id,
                          account: account.id,
                          provider: account.provider_id,
                        }}
                        label={account.label}
                        vault={
                          snapshot.subscription_providers?.includes(account.provider_id)
                            ? (snapshot.portable_credentials?.find(
                                (item) => item.account_id === account.id,
                              ) ?? null)
                            : undefined
                        }
                        onSignedIn={() => void load()}
                        expanded={editing.includes(account.id)}
                        disabled={disabled || !account.enabled || Boolean(account.revoking)}
                      />
                    ))}
                  {control && (
                    <AccountControlsPanel
                      control={control}
                      disabled={disabled || Boolean(account.revoking)}
                      onChange={() => void load()}
                      observation={native.accounts.find(
                        (item) =>
                          item.account_id === account.id &&
                          item.provider_id === account.provider_id,
                      )}
                    />
                  )}
                </ProviderAccountIdentity>
                {snapshot.agent_initiated_use?.[account.id] && (
                  <AgentInitiatedUseToggle
                    accountLabel={account.label}
                    value={snapshot.agent_initiated_use[account.id] ?? "deny"}
                    disabled={disabled || Boolean(account.revoking)}
                    onChange={(value) =>
                      void c.save({ type: "set_agent_initiated_use", id: account.id, value })
                    }
                  />
                )}
                <Stack direction="row" alignItems="center" flexWrap="wrap" gap={0.5}>
                  {owner && (snapshot.machine_browser !== undefined || editing.includes(account.id)) && (
                    <SubscriptionBrowserActions
                      account={account}
                      snapshot={snapshot}
                      save={c.save}
                      owner={owner}
                      dataset={snapshot.dataset.dataset_id}
                      disabled={disabled}
                      shared={sharedBrowser(snapshot, account.id)}
                      onSetBrowserEnabled={(enabled) =>
                        c.save({ type: "set_browser_enabled", id: account.id, enabled })
                      }
                    />
                  )}
                </Stack>
                {editing.includes(account.id) && (
                  <SubscriptionAccountEditControls
                    c={c}
                    account={account}
                    snapshot={snapshot}
                    namedOnly={namedOnly}
                    disabled={disabled}
                  />
                )}
              </Stack>
            </Paper>
          ),
        };
      }) ?? [];
  return snapshot ? identityCards(named,snapshot,load,disabled) : named;
}

function SubscriptionAccountEditControls({
  c,
  account,
  snapshot,
  namedOnly,
  disabled,
}: {
  c: SubscriptionMgmtController;
  account: NonNullable<SubscriptionMgmtController["snapshot"]>["registry"]["accounts"][number];
  snapshot: NonNullable<SubscriptionMgmtController["snapshot"]>;
  namedOnly: boolean;
  disabled: boolean;
}): React.JSX.Element {
  const { names, setNames, owner, load, save } = c;
  return (
    <Stack spacing={1}>
      <Stack direction="row" spacing={1}>
        <TextField
          size="small"
          label="Account label"
          value={names[account.id] ?? account.label}
          disabled={disabled}
          fullWidth
          sx={{ minWidth: 0 }}
          onChange={(event) => setNames((old) => ({ ...old, [account.id]: event.target.value }))}
        />
        <Button
          disabled={
            disabled ||
            !validSubscriptionLabel(names[account.id] ?? "") ||
            names[account.id]?.trim() === account.label
          }
          onClick={() => save({ type: "rename", id: account.id, label: names[account.id]!.trim() })}
        >
          Save
        </Button>
      </Stack>
      <Stack direction="row" spacing={0.5} flexWrap="wrap" useFlexGap>
        <Button
          disabled={disabled || account.revoking}
          onClick={() => save({ type: "set_enabled", id: account.id, enabled: !account.enabled })}
        >
          {account.revoking ? "Revoked access" : account.enabled ? "Disable" : "Enable"}
        </Button>
        {!namedOnly && snapshot.registry.defaults[account.provider_id] !== account.id && (
          <Button
            disabled={
              disabled ||
              !account.enabled ||
              !providerSubscriptionEnabled(snapshot, account.provider_id)
            }
            onClick={() =>
              save({
                type: "set_default",
                provider_id: account.provider_id,
                id: account.id,
              })
            }
          >
            Use by default
          </Button>
        )}
        {/* Clears each default naming it (an adopted shared-scope account is the default of every member), so it can be disabled. */}
        {!namedOnly &&
          accountDefaults(snapshot, account)
            .slice(0, 1)
            .map((provider) => (
              <Button
                key={provider}
                disabled={disabled}
                onClick={() => save({ type: "set_default", provider_id: provider, id: "default" })}
              >
                {provider === account.provider_id && accountDefaults(snapshot, account).length === 1
                  ? "Stop using by default"
                  : `Stop using by default (${provider})`}
              </Button>
            ))}
        {owner && (
          <SubscriptionRevocation
            account={account.id}
            label={account.label}
            revoking={Boolean(account.revoking)}
            owner={owner}
            dataset={snapshot.dataset.dataset_id}
            revision={snapshot.registry.revision}
            disabled={disabled}
            onChange={() => void load()}
          />
        )}
      </Stack>
      <Typography variant="caption" color="text.secondary">
        Disabling blocks access in Matrix but does not stop running processes or sign out.
        Re-enabling requires a new login.
      </Typography>
    </Stack>
  );
}
