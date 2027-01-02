import { Button, Stack, TextField, Typography } from "@mui/material";
import { useState } from "react";
import type { ProviderLoginEvent } from "./providerAuthenticationOwner";
import { SignInChoices } from "./ServiceSignInPage";
import type { LoginScope } from "./subscriptionLoginController";

/** Mounted for one account/request/challenge only. Authorization material stays
 * in this component, never in account metadata or browser recovery storage.
 */
export function SubscriptionAuthorization({ label, link, challenge, busy, checking, submit, scope, machine }: {
  label: string; link: string;
  challenge: Extract<ProviderLoginEvent, { event: "login_challenge" }>;
  busy: boolean; checking: boolean; submit: (code: string) => Promise<void>;
  /** With the login's Machine, shows `link` in the account's ordinary
   * Machine browser there. The code field stays the person's. */
  scope?: LoginScope | undefined;
  machine?: string | undefined;
}): React.JSX.Element {
  const [code, setCode] = useState("");
  const expired = () => challenge.expires_at_ms <= Date.now();
  return <Stack spacing={1.5} data-subscription-authorization={label}>
    <Typography variant="body2">
      Check that the account on the sign-in page is the one you want for <strong>{label}</strong>.
    </Typography>
    <SignInChoices browser={scope} machine={machine} label={label} url={link}
      until={challenge.expires_at_ms} disabled={busy && !checking}
      manualCopy={challenge.user_code === link || challenge.user_code?.startsWith(link + "\nDevice code ")} />
    {challenge.input_required && <Typography variant="caption" color="text.secondary">
      Copy the authorization code from the sign-in page and paste it below.
    </Typography>}
    {challenge.user_code && <Typography component="code">{challenge.user_code}</Typography>}
    {challenge.input_required && <Stack spacing={1}>
      <TextField fullWidth size="small" label={`Authorization code for ${label}`} value={code} autoComplete="off" type="password"
        helperText="Return here with the code from this sign-in. Do not use a code from another account or an older attempt."
        disabled={busy && !checking} onChange={(event) => setCode(event.target.value)} />
      <Button variant="contained" sx={{ alignSelf: "flex-start" }} disabled={busy || !code.trim()}
        onClick={() => {
          if (expired()) return;
          const input = code; setCode(""); void submit(input);
        }}>Continue</Button>
    </Stack>}
  </Stack>;
}
