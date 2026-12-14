import { useState } from "react";
import { Button, MenuItem, Select, Paper, Stack, Typography } from "@mui/material";
import { updateIdentity } from "./identityApi";
import { PREFERENCES_CHANGED } from "./aboutPreferences";
import {
  identityHandle,
  type SubscriptionAccount,
  type SubscriptionSnapshot,
} from "./subscriptionAccounts";
import type { SubscriptionCards } from "./SubscriptionManagement";

export function vendorBadge(vendor: string) {
  switch (vendor.toLowerCase()) {
    case "openai":
      return { letter: "O", name: "OpenAI" };
    case "google":
      return { letter: "G", name: "Google" };
    case "anthropic":
      return { letter: "A", name: "Anthropic" };
    default:
      return { letter: vendor, name: vendor };
  }
}
export function VendorBadge({ vendor }: { vendor: string }) {
  const badge = vendorBadge(vendor);
  return (
    <span role="img" aria-label={badge.name} title={badge.name}>
      {badge.letter}
    </span>
  );
}
export function identityRoot(account: SubscriptionAccount) {
  return account.group?.primary_identity_id ?? account.group?.identity_id ?? account.id;
}

function IdentityEditor({
  member,
  snapshot,
  load,
  disabled,
}: {
  member: SubscriptionAccount;
  snapshot: SubscriptionSnapshot;
  load: () => Promise<void>;
  disabled: boolean;
}) {
  const [selection, select] = useState("");
  const [operation, setOperation] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const group = member.group;
  const rows = snapshot.registry.accounts;
  if (!group?.linkable || rows.some((a) => a.group?.primary_identity_id === group.identity_id))
    return null;
  const unlink = !!group.primary_identity_id;
  const candidates = rows.filter(
    (a) =>
      a.id !== member.id &&
      a.group?.linkable &&
      a.group.vendor === group.vendor &&
      !a.group?.primary_identity_id &&
      (!unlink || a.group.identity_id === group.primary_identity_id),
  );
  if (!candidates.length) return null;
  const primary = candidates.find((a) => a.id === selection);
  const affected = rows.filter(
    (a) => a === member || (primary && identityRoot(a) === identityRoot(primary)),
  );
  const submit = async () => {
    if (!primary?.group || busy) return;
    setBusy(true);
    try {
      const response = await updateIdentity({
        dataset: snapshot.dataset.dataset_id,
        change: {
          operation_id: operation,
          member: group.identity_id,
          primary: primary.group.identity_id,
          member_revision: group.revision,
          primary_revision: primary.group.revision,
          registry_revision: snapshot.registry.revision,
          unlink,
          confirmed: true,
        },
      });
      if (!response.ok) {
        setError("Account changed. Review the latest grouping.");
        select("");
      } else {
        select("");
        window.dispatchEvent(new CustomEvent(PREFERENCES_CHANGED));
      }
      await load();
    } catch {
      setError("Could not confirm the change. Retry to check the same operation.");
    } finally {
      setBusy(false);
    }
  };
  return (
    <Stack spacing={1}>
      <Stack spacing={0.5}>
        {unlink ? "Detach from" : "Group under"}{" "}
        <Select
          size="small"
          displayEmpty
          inputProps={{ "aria-label": "Primary for " + identityHandle(member) }}
          value={selection}
          disabled={disabled || busy}
          onChange={(e) => {
            select(e.target.value);
            setOperation(crypto.randomUUID());
            setError("");
          }}
        >
          <MenuItem value="">Choose primary…</MenuItem>
          {candidates.map((a) => (
            <MenuItem key={a.id} value={a.id}>
              {identityHandle(a)} · Credential {a.label} · {a.provider_id} · {a.id}
            </MenuItem>
          ))}
        </Select>
      </Stack>
      {primary && (
        <>
          <Typography variant="body2">
            {vendorBadge(group.vendor).name} ·{" "}
            {affected
              .map((a) =>
                [
                  identityHandle(a),
                  "Credential " + a.label,
                  a.provider_id,
                  a.group?.kind,
                  a.id,
                ].join(" · "),
              )
              .join(" / ")}
            .{" "}
            {unlink
              ? identityHandle(member) + " will be separate from " + identityHandle(primary)
              : "These Credentials will appear under " + identityHandle(primary)}
            . Historical usage will regroup. Sign-in and access stay separate.
          </Typography>
          <Button disabled={disabled || busy} onClick={() => void submit()}>
            {unlink
              ? "Confirm separation"
              : "Confirm one upstream identity with " + identityHandle(primary) + " as primary"}
          </Button>
        </>
      )}
      {error && <span role="alert">{error}</span>}
    </Stack>
  );
}

export function identityCards(
  cards: SubscriptionCards["named"],
  snapshot: SubscriptionSnapshot,
  load: () => Promise<void>,
  disabled: boolean,
) {
  const rows = snapshot.registry.accounts;
  const byId = new Map(rows.map((a) => [a.id, a]));
  const roots = new Map(
    rows
      .filter(
        (a) =>
          a.group?.revision &&
          !a.group.primary_identity_id &&
          byId.has(a.id) &&
          cards.some((card) => card.id === a.id),
      )
      .map((a) => [a.group!.identity_id, a]),
  );
  return cards.flatMap<SubscriptionCards["named"][number]>((card) => {
    const primary = byId.get(card.id);
    if (!primary?.group?.revision) return [card];
    const root = roots.get(identityRoot(primary));
    if (!root || root.group?.vendor !== primary.group.vendor) return [card];
    if (root !== primary) return [];
    const members = cards.filter((c) => {
      const a = byId.get(c.id);
      return a && a.group?.vendor === root.group?.vendor && identityRoot(a) === identityRoot(root);
    });
    return [
      {
        ...card,
        content: (
          <Paper key={card.id} variant="outlined" sx={{ p: 1 }}>
            <Typography variant="subtitle2">
              <VendorBadge vendor={primary.group.vendor} /> {identityHandle(primary)}
            </Typography>
            {members.map((c) => {
              const a = byId.get(c.id)!;
              return (
                <Stack key={c.id} spacing={1}>
                  <Typography variant="caption">
                    {a.group?.kind === "api_key" ? "API key" : "Subscription"} ·{" "}
                    {a.group?.entitlement_id}
                  </Typography>
                  {c.content}
                  <IdentityEditor
                    key={
                      String(snapshot.registry.revision) +
                      "-" +
                      String(a.group?.revision) +
                      "-" +
                      String(primary.group?.revision)
                    }
                    member={a}
                    snapshot={snapshot}
                    load={load}
                    disabled={disabled}
                  />
                </Stack>
              );
            })}
          </Paper>
        ),
      },
    ];
  });
}
