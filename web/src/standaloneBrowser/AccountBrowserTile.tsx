import { BrowserProvider } from "./BrowserIdentity";
import { useMachineNames } from "./useMachineNames";
import { Button, Stack, Typography, Box, ButtonBase } from "@mui/material";
import { useState } from "react";
import { MachineBrowserSheet } from "../machineBrowser/MachineBrowserSheet";
import { type SubscriptionSnapshot, useSubscriptionAccounts } from "../subscriptionAccounts";
import type { BrowserIndexRow } from "./api";
import { indexDestination } from "./destination";
import { cardMatches, leaveBrowserWorkspace, useSharedCard, workspaceId } from "./route";
import { useStandaloneBrowsers } from "./store";

export function BrowserMemberPicker({
  row,
  select,
}: {
  row: BrowserIndexRow;
  select: (id: string) => void;
}) {
  const machines = useMachineNames();
  return (
    <Box sx={{ flex: 1, minHeight: 0, overflow: "auto", display: "flex", p: 2 }}>
      <Stack spacing={1.5} sx={{ width: "100%", maxWidth: 420, m: "auto", minWidth: 0 }}>
        <Box>
          <Typography variant="overline" color="text.secondary">
            Shared browser
          </Typography>
          <Typography variant="h6" sx={{ overflowWrap: "anywhere" }}>
            {row.label}
          </Typography>
          <Typography variant="body2" color="text.secondary">
            {indexDestination(row, machines)}
          </Typography>
        </Box>
        <Typography variant="body2">
          {row.accounts.length
            ? "Choose an account to open this shared browser."
            : "Link an account in Settings to open this browser."}
        </Typography>
        {row.accounts.map((member) => (
          <ButtonBase
            key={member.id}
            disabled={!member.browser_enabled}
            onClick={() => select(member.id)}
            sx={{
              textAlign: "left",
              gap: 1.5,
              p: 1.5,
              border: 1,
              borderColor: "divider",
              borderRadius: 2,
              "&:hover, &.Mui-focusVisible": {
                bgcolor: "action.hover",
                borderColor: "primary.main",
              },
              "&.Mui-disabled": { color: "text.secondary" },
            }}
          >
            <BrowserProvider provider={member.provider} />
            <Box sx={{ flex: 1, minWidth: 0 }}>
              <Typography variant="body2" fontWeight={600} sx={{ overflowWrap: "anywhere" }}>
                {member.label}
              </Typography>
              <Typography variant="caption" color="text.secondary">
                {member.provider}
              </Typography>
            </Box>
            <Typography
              variant="caption"
              color={member.browser_enabled ? "success.main" : "text.secondary"}
            >
              {member.browser_enabled ? "Browser enabled" : "Browser disabled"}
            </Typography>
          </ButtonBase>
        ))}
        <Button onClick={leaveBrowserWorkspace}>Close</Button>
      </Stack>
    </Box>
  );
}

export function AccountBrowserTile({ id }: { id: string }) {
  const state = useStandaloneBrowsers();
  const card = useSharedCard(id);
  const { data, error } = useSubscriptionAccounts();
  const row =
    state.status === "ready" ? state.index?.find((item) => workspaceId(item) === id) : undefined;
  if (!row || row.deleting || !data)
    return (
      <Stack role="status">
        <Typography>
          {state.status === "unknown" || (row && !row.deleting && !data && !error)
            ? "Loading browser…"
            : "This browser is unavailable."}
        </Typography>
        <Button onClick={leaveBrowserWorkspace}>Close</Button>
      </Stack>
    );
  if (card && !cardMatches(row, card))
    return (
      <Stack role="status">
        <Typography>
          This account’s shared browser changed. Reopen it from the account card.
        </Typography>
        <Button onClick={leaveBrowserWorkspace}>Close</Button>
      </Stack>
    );
  return (
    <IndexedMember
      key={card ? `${id}:${card.account}:${card.revision}` : id}
      row={row}
      data={data}
      initialMember={card?.account}
    />
  );
}

function IndexedMember({
  row,
  data,
  initialMember,
}: {
  row: BrowserIndexRow;
  data: SubscriptionSnapshot;
  initialMember: string | undefined;
}) {
  // A refresh may remove the member we picked. Never silently switch accounts.
  const [choice, select] = useState(
    () => initialMember ?? (row.accounts.length === 1 ? row.accounts[0]?.id : undefined),
  );
  const account = row.accounts.find((member) => member.id === choice);
  if (!account) return <BrowserMemberPicker row={row} select={select} />;
  const identity = row.origin === "shared" ? `share:${row.id}:${row.revision}` : "own";
  return (
    <MachineBrowserSheet
      key={account.id}
      open
      autoOpen
      workspaceIdentity={identity}
      owner={data.dataset.user_id}
      dataset={data.dataset.dataset_id}
      account={{ id: account.id, label: account.label, browserEnabled: account.browser_enabled }}
      onClose={leaveBrowserWorkspace}
    />
  );
}
