import { openCardBrowser } from "./standaloneBrowser/route";
import { refreshBrowsersSoon, useStandaloneBrowsers } from "./standaloneBrowser/store";
import { indexDestination } from "./standaloneBrowser/destination";
import type { SubscriptionSnapshot } from "./subscriptionAccounts";
import type { BrowserShareChange } from "./machineBrowser/BrowserShareSettings";
import { joinBlocked, shareCandidates } from "./machineBrowser/shareRules";
import { GroupsRounded } from "@mui/icons-material";
import { Button, Menu, MenuItem, Typography } from "@mui/material";
import { useState } from "react";
import { MachineBrowserSheet } from "./machineBrowser/MachineBrowserSheet";
import { type SharedBrowser, sharedCardLabel } from "./machineBrowser/shareRules";

/** The named account whose browser the controls manage. */
interface BrowserActionsAccount {
  id: string;
  label: string;
  browser_enabled?: boolean | undefined;
  revoking?: boolean | undefined;
}

/** Account-card controls for the account's Machine browser: open its panel
 * and toggle the per-account enablement (`set_browser_enabled`), which the
 * card's owner journals like every other registry write. */
export function SubscriptionBrowserActions({
  account,
  snapshot,
  save,
  owner,
  dataset,
  disabled,
  shared,
  onSetBrowserEnabled,
}: {
  account: BrowserActionsAccount;
  snapshot: SubscriptionSnapshot;
  save: (change: BrowserShareChange) => Promise<boolean>;
  owner: string;
  dataset: string;
  disabled: boolean;
  /** The shared browser profile the account uses, if any. */
  shared?: SharedBrowser | undefined;
  onSetBrowserEnabled: (enabled: boolean) => void;
}): React.JSX.Element {
  const [open, setOpen] = useState(false);
  const [anchor, setAnchor] = useState<HTMLElement | null>(null);
  const candidate = shareCandidates(snapshot).find((item) => item.browserId === account.id);
  const browsers = useStandaloneBrowsers();
  const linked =
    browsers.status === "ready"
      ? browsers.index?.find((row) => row.accounts.some((member) => member.id === account.id))
      : undefined;
  const change = async (share_id: string | null) => {
    setAnchor(null);
    if (
      candidate &&
      (await save({ type: "set_browser_share", member: candidate.member, share_id }))
    )
      refreshBrowsersSoon();
  };
  const enabled = account.browser_enabled === true;
  return (
    <>
      <Typography variant="caption" data-browser-shared={shared?.label}>
        {shared ? sharedCardLabel(shared) : `Browser · ${account.label}`}
        {linked && ` · ${indexDestination(linked)}`}
      </Typography>
      <Button
        disabled={Boolean(account.revoking)}
        color={shared ? "secondary" : "primary"}
        startIcon={shared ? <GroupsRounded fontSize="small" /> : undefined}
        aria-label={`Open browser for ${account.label}`}
        onClick={() => {
          if (!openCardBrowser(account.id, shared?.share_id)) setOpen(true);
        }}
      >
        Open
      </Button>
      {candidate && snapshot.browser_shares && (
        <>
          <Button disabled={disabled} onClick={(event) => setAnchor(event.currentTarget)}>
            Change
          </Button>
          <Menu open={!!anchor} anchorEl={anchor} onClose={() => setAnchor(null)}>
            <MenuItem disabled={!shared || disabled} onClick={() => void change(null)}>
              Use own browser
            </MenuItem>
            {snapshot.browser_shares.map((group) => {
              const reason = joinBlocked(group, candidate);
              return (
                <MenuItem
                  key={group.share_id}
                  disabled={disabled || !!reason || group.share_id === shared?.share_id}
                  onClick={() => void change(group.share_id)}
                >
                  {group.label}
                  {reason && ` · ${reason}`}
                </MenuItem>
              );
            })}
            {!snapshot.browser_shares.length && (
              <MenuItem disabled>Create a group under Shared browser first.</MenuItem>
            )}
          </Menu>
        </>
      )}
      <Button
        disabled={disabled || Boolean(account.revoking)}
        onClick={() => onSetBrowserEnabled(!enabled)}
      >
        {enabled ? "Disable browser" : "Enable browser"}
      </Button>
      {open && (
        <MachineBrowserSheet
          key={account.id}
          open
          onClose={() => setOpen(false)}
          owner={owner}
          dataset={dataset}
          account={{ id: account.id, label: account.label, browserEnabled: enabled }}
          onEnableBrowser={() => onSetBrowserEnabled(true)}
          enabling={disabled}
        />
      )}
    </>
  );
}
