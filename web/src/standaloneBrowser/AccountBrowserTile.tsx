import { Button, Stack, Typography } from "@mui/material";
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
  return (
    <Stack spacing={1} alignItems="center" justifyContent="center" sx={{ flex: 1 }}>
      <Typography variant="h6">{row.label}</Typography>
      <Typography>{indexDestination(row)}</Typography>
      <Typography>
        {row.accounts.length
          ? "Choose an account to open this shared browser."
          : "Link an account in Settings to open this browser."}
      </Typography>
      {row.accounts.map((member) => (
        <Button key={member.id} onClick={() => select(member.id)}>
          {member.provider} · {member.label}
        </Button>
      ))}
      <Button onClick={leaveBrowserWorkspace}>Close</Button>
    </Stack>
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
