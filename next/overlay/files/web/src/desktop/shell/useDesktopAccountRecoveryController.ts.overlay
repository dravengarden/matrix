import { useMemo, useRef, useState } from "react";
import { acknowledgeUncertainEffect } from "../../accountControls";
import { useSessionAccountControl } from "../../SessionAccountControl";
import { useProviderQuotaSlice, requestUsageRefresh } from "../../useSessionMetaStore";
import { useSubscriptionAccounts } from "../../subscriptionAccounts";
import { useNativeAccountUsage } from "../../nativeAccountUsage";
import { sessionAccountQuota } from "../../usageAccounts";
import {
  exhaustedAccountUsageLimits,
  providerUsageAccount,
  shortResetTime,
} from "../../usageLimits";
import { sameEffect, type UncertainEffect } from "./resilienceModel";
import type { DesktopShellResilienceHostProps } from "../DesktopShellResilienceHost";

/** Session-scoped account recovery, using only shared Controller snapshots.
 * Manage/switch are stage-owned actions, supplied by T3.1. */
export function useDesktopAccountRecoveryController(
  sessionId: string,
  provider: string,
  manage: () => void,
  switchAccount: () => void,
): Pick<DesktopShellResilienceHostProps, "account" | "uncertain"> {
  const { snapshot, sessions, session } = useProviderQuotaSlice(sessionId, provider);
  const { parked, title, own, refresh } = useSessionAccountControl(session);
  const { data: accounts } = useSubscriptionAccounts();
  const native = useNativeAccountUsage(accounts?.registry.revision);
  const quota = useMemo(
    () => sessionAccountQuota(snapshot, accounts, sessions, session, native.accounts),
    [snapshot, accounts, sessions, session, native.accounts],
  );
  const exhausted = exhaustedAccountUsageLimits(quota);
  const current = parked?.uncertain
    ? {
        session: sessionId,
        method: parked.uncertain.method,
        sequence: String(parked.uncertain.sequence),
      }
    : null;
  const [captured, setCaptured] = useState<UncertainEffect | null>(null);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState("");
  const busy = useRef(false);
  const latest = useRef(current);
  latest.current = current;
  const dismiss = () => {
    if (!busy.current) setCaptured(null);
  };
  const confirm = async (target: UncertainEffect) => {
    if (busy.current || !sameEffect(target, latest.current)) return;
    busy.current = true;
    setSaving(true);
    setError("");
    try {
      await acknowledgeUncertainEffect(target.session, Number(target.sequence));
      setCaptured(null);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : "Not acknowledged.");
    } finally {
      busy.current = false;
      setSaving(false);
      void refresh();
    }
  };
  const uncertain = captured
    ? {
        captured,
        current,
        saving,
        error,
        dismiss,
        confirm: (effect: UncertainEffect) => {
          void confirm(effect);
        },
      }
    : undefined;
  const named = native.accounts.find(
    (account) => account.account_id === session?.provider_account_id,
  );
  const serviceAccount =
    session && (!session.provider_account_id || session.provider_account_id === "default")
      ? providerUsageAccount(provider, session.provider_version, session.provider_generation_digest)
      : undefined;
  const refreshUsage = named?.available
    ? () => {
        void native.refresh(named.account_id);
      }
    : serviceAccount
      ? () => {
          void requestUsageRefresh(serviceAccount);
        }
      : undefined;
  const account = parked
    ? {
        recovery: {
          kind: current ? ("uncertain" as const) : ("parked" as const),
          account: title,
          detail: parked.text,
          ...(own ? {} : { manage }),
          ...(current
            ? {
                acknowledge: () => {
                  setError("");
                  setCaptured(current);
                },
              }
            : {}),
        },
      }
    : exhausted.length
      ? {
          recovery: {
            kind: "exhausted" as const,
            account: title,
            detail: exhausted
              .map((limit) =>
                limit.resetsAt === undefined
                  ? `${limit.label} limit`
                  : `${limit.label} resets ${shortResetTime(limit.resetsAt)}`,
              )
              .join(" · "),
            manage: switchAccount,
            ...(refreshUsage ? { refresh: refreshUsage } : {}),
          },
        }
      : undefined;
  return { ...(account ? { account } : {}), ...(uncertain ? { uncertain } : {}) };
}
