import { Stack, Link, TextField } from "@mui/material";
import { useState, useRef } from "react";
import { useServiceSettings, type ProviderRow } from "../service/useServiceSettings";
import { barsRelease, heldAccountText } from "../service/accountHold";
import { SERVICE_LATER } from "../service/serviceFunctions";
import { ConfirmSheet } from "../Sheet";
import { Action, Text } from "../ui/primitives";
import { SettingsCard, SettingsGroup } from "./v4/SettingsCard";

interface Login {
  request_id: string;
  state: string;
  verification_url?: string;
  user_code?: string;
  input_required?: boolean;
  expires_at_ms: number;
}
type Command = (row: ProviderRow, command: object) => Promise<Login | undefined>;

interface AccountCommand {
  tag: string;
  operation?: string;
  request_id?: string | undefined;
  generation?: number;
  code?: string;
}

async function send(row: ProviderRow, command: object): Promise<Login | undefined> {
  const run = (globalThis as { matrixAccountAction?: Command }).matrixAccountAction;
  if (!run) throw new Error();
  return run(row, command);
}

function outcome(tag: string, state: string | undefined): string {
  if (tag === "logout") return "Sign-out requested. Check account state.";
  if (state === "completed") return "Sign-in complete";
  if (state === "failed") return "Sign-in failed";
  if (state === "cancelled") return "Sign-in cancelled";
  return "Check sign-in to see the next step.";
}

const releasable = (row: ProviderRow) => (row.release ?? []).map((hold) => hold.reason);

export function ReleaseHold(props: { row: ProviderRow; busy: boolean; release: () => Promise<void> }) {
  const { row, busy, release } = props;
  const reasons = releasable(row);
  const barred = barsRelease(reasons);
  const [open, setOpen] = useState(false);
  const confirmed = () => {
    setOpen(false);
    return release();
  };
  return (
    <>
      <Action variant="ghost" disabled={busy || barred} onClick={() => setOpen(true)}>
        Release
      </Action>
      <ConfirmSheet
        open={open && !barred}
        onClose={() => setOpen(false)}
        title="Release the account?"
        confirm={{ label: "Release", disabled: busy, onConfirm: confirmed }}
      >
        {row.provider} · {row.label} is on hold: {row.holds.join(", ")}.{" "}
        {heldAccountText(reasons, row.provider)}
      </ConfirmSheet>
    </>
  );
}

function ProviderAccount({ row }: { row: ProviderRow }) {
  const [busy, setBusy] = useState(false);
  const running = useRef(false);
  const [confirm, setConfirm] = useState(false);
  const [login, setLogin] = useState<Login>();
  const [code, setCode] = useState("");
  const [message, setMessage] = useState("");
  // One gesture at a time. What is lost on the way is unknown, never repeated.
  async function once(work: () => Promise<string>) {
    if (running.current) return;
    running.current = true;
    setBusy(true);
    try {
      setMessage(await work());
    } catch {
      setMessage("Outcome unknown. Check account state before trying again.");
    } finally {
      running.current = false;
      setBusy(false);
      window.dispatchEvent(new Event("matrix-settings-change"));
    }
  }
  const act = (command: AccountCommand) =>
    once(async () => {
      setConfirm(false);
      setCode("");
      setLogin(undefined);
      const result = await send(row, command);
      if (result && ["sending", "sent"].includes(result.state)) setLogin(result);
      return outcome(command.tag, result?.state);
    });
  const release = () =>
    once(async () => {
      // Exactly the holds that the person saw.
      for (const { id, reason } of row.release ?? []) await send(row, { tag: "release", id, reason });
      return "Released. A session that stopped waits for its Resume.";
    });
  const pending = row.pending || !!login;
  return (
    <Stack spacing={1}>
      <Text role="body">
        {row.provider} · {row.label} ·{" "}
        {row.uncertain
          ? "Sign-out unconfirmed"
          : row.signed_in
            ? "Signed in"
            : pending
              ? "Sign-in pending"
              : "Signed out"}
      </Text>
      {row.holds.map((reason, index) => (
        <Text key={index} role="body">
          On hold · {reason}
        </Text>
      ))}
      {!!row.release?.length && (
        <Text role="body">{heldAccountText(releasable(row), row.provider)}</Text>
      )}
      {(!row.can_logout || !row.can_login) && (
        <Text role="micro" tone="muted">
          {row.signed_in
            ? "Sign out requires an idle account and a supported Machine."
            : !row.can_login
              ? SERVICE_LATER
              : "Sign in to use this account."}
        </Text>
      )}
      <Stack direction="row" flexWrap="wrap" gap={1}>
        <Action
          variant="ghost"
          disabled={busy || !row.can_login}
          onClick={() =>
            void act(
              pending
                ? { tag: "login_status", request_id: login?.request_id }
                : { tag: "begin_login", operation: crypto.randomUUID() },
            )
          }
        >
          {pending ? "Check sign-in" : "Sign in"}
        </Action>
        <Action variant="ghost" disabled={busy || !row.can_logout} onClick={() => setConfirm(true)}>
          Sign out
        </Action>
        {!!row.release?.length && <ReleaseHold row={row} busy={busy} release={release} />}
        {login && (
          <Action
            variant="ghost"
            disabled={busy}
            onClick={() => void act({ tag: "cancel_login", request_id: login.request_id })}
          >
            Cancel sign-in
          </Action>
        )}
      </Stack>
      {message && <Text role="body">{message}</Text>}
      {login?.verification_url && login.expires_at_ms > Date.now() && (
        <>
          <Link target="_blank" rel="noopener noreferrer" href={login.verification_url}>
            Continue with provider
          </Link>
          {login.user_code && <Text role="body">Device code · {login.user_code}</Text>}
          {login.input_required && (
            <Stack spacing={1}>
              <TextField
                type="password"
                autoComplete="off"
                label="Provider response"
                value={code}
                onChange={(e) => setCode(e.target.value)}
              />
              <Action
                variant="ghost"
                disabled={busy || !code.trim()}
                onClick={() =>
                  void act({ tag: "submit_login_code", request_id: login.request_id, code })
                }
              >
                Submit response
              </Action>
            </Stack>
          )}
        </>
      )}
      <ConfirmSheet
        open={confirm}
        onClose={() => setConfirm(false)}
        title="Sign out?"
        confirm={{
          label: "Sign out",
          color: "error",
          disabled: !row.can_logout,
          onConfirm: () =>
            act({ tag: "logout", generation: row.generation, operation: crypto.randomUUID() }),
        }}
      >
        Sign out of {row.provider} · {row.label} on this Machine?
      </ConfirmSheet>
    </Stack>
  );
}

export function ServiceAccounts() {
  const accounts = useServiceSettings("providers");
  return (
    <SettingsGroup title="Accounts" shortcuts="as">
      <SettingsCard title="Accounts & sign-in" shortcut="A" initiallyOpen>
        <Stack spacing={2}>
          {!accounts?.length && (
            <Text role="body">
              {accounts === null
                ? "Connection problem"
                : accounts
                  ? "No accounts"
                  : "Loading accounts…"}
            </Text>
          )}
          <Action variant="ghost" disabled>Claude · DeepSeek — {SERVICE_LATER}</Action>
          <Action variant="ghost" disabled>Pi · Anthropic — {SERVICE_LATER}</Action>
          {accounts?.map((row) => (
            <ProviderAccount key={row.label + ":" + row.generation} row={row} />
          ))}
        </Stack>
      </SettingsCard>
      <SettingsCard title="Model supply & endpoints" shortcut="S" held={SERVICE_LATER}>
        {null}
      </SettingsCard>
    </SettingsGroup>
  );
}
