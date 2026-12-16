import { cssTint, tokenVar } from "../ui/themes/variables";
import { Box, ButtonBase, CircularProgress } from "@mui/material";
import { useCallback, useEffect, useRef, useState } from "react";
import {
  type ConnectionStore,
  UpdateActionPill,
  updateFillShare,
  updateFillSx,
  updateHairlineSx,
  updateShowsHairline,
  useAutoUpdate,
} from "@cowboy/app-shell";
import { confirmationHaptic } from "../haptic";
import { canApplyUpdateNow } from "./shell/mobileShellStore";
import { useClientUpdateSettings } from "../clientUpdatePreferences";
import { markUpdateSwapping } from "../updateAttempt";
import {
  fetchReadyMatrixVersion,
  mobileUpdateAnnouncement,
  mobileUpdateBanner,
  type MobileUpdatePhase,
} from "./mobileUpdateVersion";

/**
 * The phone installs a deployed build by itself, and the bar that says so is
 * also the way to have it now.
 *
 * The bits are fetched the instant a deploy is detected, and the bar fills with
 * that download, so the press it offers is honest: by the time it reads
 * "Reload", the new build is wholly on the device and the swap needs no network
 * at all. Pressing earlier is allowed and means the same thing — take it as
 * soon as it lands — which is why the control is never disabled. A disabled
 * control on a phone reads as broken, and it would make the user watch a
 * progress bar for permission to say what they already decided.
 *
 * The device preference selects a countdown or a manual press. Positive
 * countdowns wait for a real pause; zero explicitly applies as soon as the
 * complete download is ready. Both products use the same preference.
 *
 * Connectivity itself is not a banner here: the sync status pill
 * (`MobileSyncPill`) presents outages, reconnects and queued work.
 */

export function MobileConnectionBanner(
  { store }: { readonly store: ConnectionStore },
): React.JSX.Element | null {
  const rawBanner = store.useConnectionBanner();
  const settings = useClientUpdateSettings();
  const banner = rawBanner?.kind === "update" ? rawBanner : undefined;
  const isUpdate = banner?.kind === "update";
  const [readyVersion, setReadyVersion] = useState<string>();
  const update = useAutoUpdate(store, {
    canApplyUpdate: canApplyUpdateNow,
    automatic: settings.mode === "automatic",
    countdownSecs: settings.countdownSecs,
    beforeReload: useCallback((): void => {
      markUpdateSwapping(globalThis.localStorage, readyVersion ?? "unknown", Date.now());
    }, [readyVersion]),
  });
  useEffect(() => {
    if (!isUpdate) {
      setReadyVersion(undefined);
      return undefined;
    }
    let cancelled = false;
    void (async (): Promise<void> => {
      const registration = "serviceWorker" in navigator
        ? await navigator.serviceWorker.getRegistration()
        : undefined;
      const version = await fetchReadyMatrixVersion(
        undefined,
        registration?.waiting?.scriptURL,
      );
      if (!cancelled) setReadyVersion(version);
    })();
    return (): void => {
      cancelled = true;
    };
  }, [isUpdate]);
  // One tick when the download lands, so the user can look away during it and
  // still know the press is now instant.
  const arrived = useRef(false);
  useEffect(() => {
    if (update.phase !== "ready") {
      if (update.phase === "downloading") arrived.current = false;
      return;
    }
    if (arrived.current || !update.streamed) return;
    arrived.current = true;
    if (globalThis.document.visibilityState === "visible") confirmationHaptic();
  }, [update.phase, update.streamed]);
  if (!banner) return null;
  // Twice is not bad luck: nothing useful is left to offer (see UpdatePhase).
  if (update.phase === "abandoned") return null;
  const phase: MobileUpdatePhase = update.phase === "rejected"
    ? { kind: "rejected" }
    : update.phase === "reloading"
    ? { kind: "reloading" }
    : update.phase === "failed"
    ? { kind: "failed", requested: update.requested }
    : update.phase === "downloading"
    ? { kind: "downloading", progress: update.progress, requested: update.requested }
    : { kind: "ready", secs: update.held ? undefined : update.secs };
  const copy = mobileUpdateBanner(readyVersion, phase);
  const label = mobileUpdateAnnouncement(copy);
  const share = updateFillShare(update.phase, update.progress);

  // Every download is a line at the top edge of the app, under the
  // system clearance so the status bar cannot cover it, and nothing else. It
  // carries no words, takes no space anyone was using, and answers no touch.
  if (updateShowsHairline(update.phase)) {
    return (
      <Box
        aria-hidden
        data-cowboy-update-hairline={String(Math.round(share * 100))}
        sx={(theme) => ({
          position: "absolute",
          top: "var(--matrix-system-top-clearance, var(--cowboy-system-top-clearance, 0px))",
          left: 0,
          right: 0,
          height: 3,
          pointerEvents: "none",
          zIndex: theme.zIndex.appBar + 2,
          ...updateHairlineSx(
            (opacity: number) => cssTint(tokenVar("accent.solid"), opacity),
            share,
            update.streamed,
            true,
          ),
        })}
      />
    );
  }

  return (
    <ButtonBase
      aria-live="polite"
      aria-label={label}
      // No ripple: the bar is its own progress fill, and a ripple would lay a
      // second animated layer over the pager chrome. The press answers in the
      // label, which is the feedback that means anything here.
      disableRipple
      disabled={update.phase === "reloading"}
      onClick={update.requestUpdate}
      sx={(theme) => ({
        position: "absolute",
        top: 0,
        left: 0,
        right: 0,
        width: "100%",
        maxWidth: "100%",
        boxSizing: "border-box",
        display: "flex",
        alignItems: "center",
        justifyContent: "center",
        flexWrap: "wrap",
        gap: 1,
        px: 2,
        py: 0.75,
        pt: "calc(var(--matrix-system-top-clearance, var(--cowboy-system-top-clearance, 0px)) + 6px)",
        color: update.phase === "rejected" ? "warning.contrastText" : "var(--cb-accent-onSolid)",
        fontSize: "0.8125rem",
        fontWeight: 600,
        zIndex: theme.zIndex.appBar + 2,
        // MobileProductShell mounts this overlay outside the swipe pager.
        // Keep the transformed fill out of both moving and peek surfaces.
        // A rollback is not an announcement of something new; it is a warning
        // about something that failed, and it wears that colour.
        ...updateFillSx(
          update.phase === "rejected" ? theme.palette.warning.main : tokenVar("accent.solid"),
          update.phase === "rejected" ? theme.palette.warning.dark : tokenVar("accent.solidHover"),
          share,
          update.streamed,
          true,
        ),
      })}
    >
      {(update.phase === "reloading" ||
        (update.phase === "downloading" && update.progress === undefined)) && (
        <CircularProgress size={14} color="inherit" thickness={5} />
      )}
      <span>{copy.text}</span>
      {copy.action !== undefined && <UpdateActionPill action={copy.action} />}
    </ButtonBase>
  );
}
