import { SignInChoices } from "./ServiceSignInPage";
import type { LoginScope } from "./subscriptionLoginController";
import { Button, Link, Stack, Typography } from "@mui/material";
import { useEffect, useState } from "react";
import { copyText } from "./clipboard";
import { openExternalUrl, shouldRouteExternalClick } from "./openExternal";
import type { ProviderLoginEvent } from "./providerAuthenticationOwner";

const device = "https://auth.openai.com/codex/device";
type Challenge = Extract<ProviderLoginEvent, { event: "login_challenge" }>;

export function deviceCode(challenge: Challenge): string | undefined {
  const url = challenge.verification_url;
  if (challenge.provider !== "codex" || challenge.input_required || challenge.secret_input ||
      (url !== device && url !== "https://auth.openai.com/device")) return;
  // The legacy copy-only view prepends its address on accounts without a
  // Machine browser. Never derive a navigation target from that text.
  const prefix = url + "\nDevice code ";
  const raw = challenge.user_code;
  const code = raw?.startsWith(prefix) ? raw.slice(prefix.length) : raw;
  return code && /^[a-zA-Z0-9-]{1,64}$/.test(code) ? code : undefined;
}

export function CodexDeviceSignIn({ label, code, until, zh, url, browser, machine, disabled }: {
  url: string; browser: LoginScope; machine?: string | undefined; disabled: boolean;
  label: string;
  code: string;
  until: number;
  zh: boolean;
}) {
  const [now, setNow] = useState(Date.now);
  const [copied, setCopied] = useState<boolean>();
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(timer);
  }, []);
  const left = Math.ceil((until - Math.max(now, Date.now())) / 1000);
  if (left <= 0) return null;
  const time = `${Math.floor(left / 60)}:${String(left % 60).padStart(2, "0")}`;
  return (
    <Stack spacing={1} data-subscription-authorization={label}>
      <SignInChoices browser={browser} machine={machine} label={label} url={url} until={until} disabled={disabled} zh={zh} />
      <Typography variant="body2">
        {zh ? "确认账号后输入代码。" :
          "Check the account, then enter this code on the sign-in page."}
      </Typography>
      <Link href={url} target="_blank" rel="noopener noreferrer" sx={{ overflowWrap: "anywhere" }}
        onClick={(event) => {
          if (disabled || Date.now() >= until) return event.preventDefault();
          if (shouldRouteExternalClick(event)) {
            event.preventDefault();
            openExternalUrl(url);
          }
        }}>
        {url}
      </Link>
      <Stack direction="row" alignItems="center" spacing={1.5} useFlexGap flexWrap="wrap">
        <Typography component="code" dir="ltr" sx={{
          fontFamily: "monospace", fontSize: "2rem", fontWeight: 700, letterSpacing: ".06em",
          userSelect: "all", overflowWrap: "anywhere",
        }}>{code}</Typography>
        <Button variant="contained" onClick={() => {
          if (Date.now() < until) void copyText(code).then(setCopied);
        }}>{zh ? "复制代码" : "Copy code"}</Button>
      </Stack>
      {copied !== undefined && (
        <Typography role="status" variant="body2">
          {copied ? (zh ? "代码已复制。" : "Code copied.") :
            (zh ? "请选中代码并手动复制。" : "Select the code and copy it manually.")}
        </Typography>
      )}
      <Typography variant="body2" color="text.secondary">
        {zh ? `代码有效期还剩 ${time}。登录后请返回 Matrix。` :
          `Code expires in ${time}. Return to Matrix after signing in.`}
      </Typography>
    </Stack>
  );
}
