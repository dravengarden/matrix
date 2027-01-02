import { useState } from "react";
import { loginLink } from "./subscriptionLoginController";
import { copyText } from "./clipboard";
import { openAuthenticationUrl } from "./openExternal";
import { Alert, Button, Typography, Stack } from "@mui/material";
import { useReliableTouchTap } from "./useReliableTouchTap";
import { LinkBrowserEntry } from "./machineBrowser/LinkBrowserEntry";
import { ProviderAccountSwitch } from "./ProviderAccountSwitch";
import type { ProviderAuthenticationFlow, ProviderLoginEvent } from "./providerAuthenticationOwner";
import { resolveProviderAuthenticationPresentation } from "@cowboy/provider-ui";
import { productSyncPrincipal } from "./productSyncIdentity";
import { type ServiceSignInBrowser, serviceSignInBrowser } from "./serviceSignInBrowser";
import { useSubscriptionAccounts } from "./subscriptionAccounts";

/** Where the open Service sign-in of `provider` may show its link. */
export function useServiceSignInBrowser(provider: string | undefined): ServiceSignInBrowser | undefined {
  const { data } = useSubscriptionAccounts();
  return provider === undefined ? undefined : serviceSignInBrowser(data, productSyncPrincipal(), provider);
}

export function SignInChoices({ url, until, disabled, machine, browser, label, zh = false, pageTap, onCopyLink, manualCopy = false }: {
  url: string;
  until: number;
  disabled: boolean;
  machine?: string | undefined;
  browser?: { owner: string; dataset: string; account: string } | undefined;
  label: string;
  zh?: boolean;
  pageTap?: ReturnType<typeof useReliableTouchTap<HTMLButtonElement>>;
  onCopyLink?: () => void;
  manualCopy?: boolean | undefined;
}) {
  const link = loginLink(url);
  const [copied, setCopied] = useState<boolean>();
  const tap = useReliableTouchTap<HTMLButtonElement>(() => {
    if (!disabled && link && Date.now() < until) openAuthenticationUrl(link);
  });
  const copy = useReliableTouchTap<HTMLButtonElement>(() => {
    if (disabled || !link || Date.now() >= until) return;
    if (onCopyLink) onCopyLink();
    else void copyText(link).then(setCopied);
  });
  if (!link || Date.now() >= until) return null;
  const device = (primary: boolean) => (
    <Stack spacing={0.75}>
      <Button variant={primary ? "contained" : "outlined"} disabled={disabled} {...(pageTap ?? tap)}>
        {zh ? "在此设备上打开登录页面" : "Open sign-in on this device"}
      </Button>
      <Typography variant="caption" color="text.secondary">
        {zh ? "在此设备上打开会使用此设备的网络。登录后请返回 Matrix。" :
          "Opening here uses this device’s network. Return to Matrix after signing in."}
      </Typography>
      {!manualCopy && <Button disabled={disabled} {...copy}>{zh ? "复制链接" : "Copy link"}</Button>}
      {copied !== undefined && <Typography variant="caption" role="status">
        {copied ? zh ? "链接已复制。" : "Link copied." : zh ? "无法复制链接。" : "Could not copy the link."}
      </Typography>}
    </Stack>
  );
  return browser && machine ? (
    <LinkBrowserEntry owner={browser.owner} dataset={browser.dataset} account={browser.account}
      label={label} machine={machine} url={link} disabled={disabled} device={device} zh={zh} />
  ) : (
    <>
      <Typography variant="caption" color="text.secondary">
        {zh ? "Machine 浏览器暂不可用。" : "The Machine browser is unavailable."}
      </Typography>
      {device(true)}
    </>
  );
}

export function ServiceSignInPage({
  browser,
  flow,
  challenge,
  busy,
  pageTap,
  onCopyLink,
  onOpen,
  notice,
}: {
  browser: ServiceSignInBrowser | undefined;
  flow: ProviderAuthenticationFlow;
  challenge: Extract<ProviderLoginEvent, { event: "login_challenge" }>;
  busy: boolean;
  externalAction: string | undefined;
  pageTap: ReturnType<typeof useReliableTouchTap<HTMLButtonElement>>;
  onCopyLink: () => void;
  onOpen: () => void;
  notice: string;
}): React.JSX.Element {
  if (!loginLink(challenge.verification_url) || Date.now() >= challenge.expires_at_ms) return <Alert severity="info">Request a new sign-in link.</Alert>;
  return (
    <Stack spacing={1} data-service-sign-in-browser>
      <SignInChoices key={challenge.request_id} browser={browser?.kind === "machine" ? browser : undefined}
        machine={flow.machineId} label={flow.credentialTitle} url={challenge.verification_url}
        until={challenge.expires_at_ms} disabled={busy} pageTap={pageTap} onCopyLink={onCopyLink} />
      {challenge.user_code && <Typography variant="caption">Enter the device code on the sign-in page.</Typography>}
      {resolveProviderAuthenticationPresentation(flow.provider.manifest.authentication) === "account" && (
        <ProviderAccountSwitch
          key={flow.requestId}
          disabled={busy}
          requiresCode={Boolean(challenge.input_required)}
          onCopy={onCopyLink}
          onOpen={onOpen}
          notice={notice}
        />
      )}
      {notice
        ? (
          <Alert
            severity={notice.startsWith(
                "Could not",
              )
              ? "warning"
              : "info"}
          >
            {notice}
          </Alert>
        )
        : null}
    </Stack>
  );
}
