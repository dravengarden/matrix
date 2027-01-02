import { Button, Typography } from "@mui/material";
import { useEffect, useState } from "react";
import { productSessionSignal } from "../productSessionEnd";
import { productSyncPrincipal } from "../productSyncIdentity";
import { type MachineBrowserApi, machineBrowserApi } from "./api";
import { linkBrowserOffered } from "./entryRules";
import { linkRequiresControllerUpgrade } from "./linkNavigation";
import { MachineBrowserSheet } from "./MachineBrowserSheet";

export function LinkBrowserEntry({
  owner,
  dataset,
  account,
  label,
  machine,
  url,
  disabled,
  device,
  zh = false,
  api = machineBrowserApi,
}: {
  owner: string;
  dataset: string;
  account: string;
  label: string;
  machine: string;
  url: string;
  disabled: boolean;
  device: (primary: boolean) => React.JSX.Element;
  zh?: boolean;
  api?: MachineBrowserApi;
}): React.JSX.Element | null {
  /** `undefined` while the browser read is pending. */
  const [offered, setOffered] = useState<boolean>();
  const [expectedBrowser, setExpectedBrowser] = useState<string>();
  const [open, setOpen] = useState(false);
  const [attempt, setAttempt] = useState(0);
  useEffect(() => {
    const abort = new AbortController();
    setOffered(undefined);
    setExpectedBrowser(undefined);
    api
      .read(
        account,
        AbortSignal.any([abort.signal, productSessionSignal(), AbortSignal.timeout(15_000)]),
        machine,
      )
      .then(
        (read) => {
          if (!abort.signal.aborted && productSyncPrincipal() === owner) {
            const upgrade = linkRequiresControllerUpgrade(read, read.browser_identity);
            const ok = !upgrade && linkBrowserOffered(read, machine);
            setOffered(ok);
            setExpectedBrowser(ok ? read.browser_identity : undefined);
          }
        },
        () => {
          if (!abort.signal.aborted) {
            setOffered(false);
            setExpectedBrowser(undefined);
          }
        },
      );
    return () => abort.abort();
  }, [account, api, machine, owner, attempt]);
  return (
    <>
      {offered ? (
        <Button variant="contained" disabled={disabled} onClick={() => setOpen(true)}>
          {zh ? "在此账号的 Machine 浏览器中登录" : "Open sign-in in this account’s Machine browser"}
        </Button>
      ) : (
        <Typography variant="caption" color="text.secondary" data-link-browser-unavailable={offered === false ? "" : undefined}>
          {offered === undefined
            ? zh ? "正在检查 Machine 浏览器…" : "Checking this account’s Machine browser…"
            : zh ? "Machine 浏览器暂不可用。" : "The Machine browser is unavailable."}
        </Typography>
      )}
      {device(!offered)}
      {offered === false && (
        <Button size="small" sx={{ alignSelf: "flex-start" }} disabled={disabled} onClick={() => setAttempt((n) => n + 1)}>
          {zh ? "重新检查 Machine 浏览器" : "Check Machine browser again"}
        </Button>
      )}
      {offered && open && (
        <MachineBrowserSheet
          key={`${account}:${machine}`}
          open
          onClose={() => setOpen(false)}
          owner={owner}
          dataset={dataset}
          account={{ id: account, label, browserEnabled: true }}
          purpose="sign_in"
          link={{ url, machine, expectedBrowser }}
        />
      )}
    </>
  );
}
