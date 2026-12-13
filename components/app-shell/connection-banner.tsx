// ConnectionBanner — the unified connection / version banner.
//
// One floating top bar + one store policy for every app that lives behind a
// long-lived socket and ships its own build id. Ported verbatim (behavior +
// visual) from liveview's connectionStore.ts + ReconnectBanner.tsx; cowboy now
// shares it too, so the two apps behave identically.
//
// The store side is a FACTORY (createConnectionStore) returning a fresh,
// self-contained instance — each app holds its own singleton. The app's own
// socket layer drives the reconnect side (connectionReady / connectionLost); the
// version side is probed after each reconnect and whenever the tab returns to
// the foreground. The three states:
//   - red "down"          — reconnect has failed reconnectBannerThreshold times
//                           in a row (a blip that recovers on the first retry
//                           stays silent);
//   - green "reconnected" — the socket came back after a surfaced outage;
//                           auto-dismissed after reconnectedDismissMs;
//   - blue "update"       — a redeploy was detected; the floating overlay
//                           downloads the deployed build at once, fills with
//                           that progress, and reloads into it on its own —
//                           or the instant the bar is pressed.
//
// Only the banner is shared React state (read via useConnectionBanner); the
// socket itself stays in the app, which just reports open/close here and reads
// back the backoff delay.

import { alpha, Box, ButtonBase, CircularProgress } from "@mui/material";
import type { SxProps } from "@mui/material";
import type { Theme } from "@mui/material/styles";
import CheckIcon from "@mui/icons-material/Check";
import RefreshIcon from "@mui/icons-material/Refresh";
import {
  type ReactNode,
  useCallback,
  useEffect,
  useRef,
  useState,
  useSyncExternalStore,
} from "react";
import {
  tickUpdateCountdown,
  updateAllowed,
  type UpdatePhase,
  updateReloadsNow,
} from "./update-policy.ts";
import {
  updateFillShare,
  updateFillSx,
  updateHairlineSx,
  updatePercentLabel,
  updateShowsHairline,
} from "./update-presentation.ts";
import { createReconnectBackoff } from "./reconnect-backoff.ts";

export type BannerKind = "down" | "reconnected" | "update";
export interface Banner {
  readonly kind: BannerKind;
  readonly version?: string;
}

export interface ConnectionStoreOptions {
  /** Build-id probe endpoint. liveview "/api/version", cowboy "/version". */
  readonly versionUrl: string;
  /** A cache-first client must compare the build it actually loaded, not a
   *  network version sampled after boot. All update hints use this authority. */
  readonly updateProbe?: (trigger: string) => Promise<{
    current: string;
    available?: string | undefined;
  }>;
  /** Surface the red banner once this many consecutive (re)connect cycles fail.
   *  Default 2 — a single dropped frame that recovers on the first retry stays
   *  silent; only a real outage raises the banner. */
  readonly reconnectBannerThreshold?: number;
  /** Cap the exponential backoff so a long outage doesn't hammer the server.
   *  Default 15000ms. */
  readonly reconnectBackoffMaxMs?: number;
  /** How long the green "reconnected" flash lingers before auto-dismissing.
   *  Default 4000ms. */
  readonly reconnectedDismissMs?: number;
}

export interface ConnectionStore {
  /** Call from the app's socket on a successful (re)open. Clears the failure
   *  count, flashes green if a red banner was up, then probes for a new build. */
  connectionReady(): void;
  /** Call from the app's socket on close. Raises the red banner once retries
   *  have failed past the threshold and returns the backoff delay (ms) the app
   *  should wait before its next attempt. */
  connectionLost(): number;
  /** An update hint. A configured updateProbe verifies it before surfacing the
   *  same visible countdown used by the other lifecycle checks. */
  updateAvailable(): void;
  /** False means the probe was inconclusive and may retry on network recovery. */
  checkForUpdate(trigger?: string): Promise<boolean>;
  /** Have the service worker cache the deployed shell and its boot assets,
   *  reporting each landed batch. The running build is untouched, so this may
   *  start the moment a deploy is detected. */
  downloadUpdate(
    onProgress: (done: number, total: number) => void,
    retry?: boolean,
  ): Promise<UpdateDownload>;
  /** Swap the running build for the downloaded one. */
  reloadIntoUpdate(downloaded: UpdateDownload): Promise<void>;
  /** Probe for a new build whenever the tab returns to the foreground. Returns a
   *  cleanup fn for the effect. */
  watchForegroundVersion(): () => void;
  /** useSyncExternalStore over this instance's banner. */
  useConnectionBanner(): Banner | undefined;
  /** The current known build id — for cache-busting fetches keyed on the build. */
  version(): string | undefined;
}

// Surface the red banner once this many consecutive (re)connect cycles fail.
const DEFAULT_RECONNECT_BANNER_THRESHOLD = 2;
// Cap the exponential backoff so a long outage doesn't hammer the server.
const DEFAULT_RECONNECT_BACKOFF_MAX_MS = 15_000;
// How long the green "reconnected" flash lingers before auto-dismissing.
const DEFAULT_RECONNECTED_DISMISS_MS = 4000;

const SHELL_REFRESH_TIMEOUT_MS = 30_000;

type ShellMessage = {
  ok?: boolean;
  type?: string;
  done?: number;
  total?: number;
  rolledBack?: boolean;
  attempts?: number;
};

/** Ask the controlling service worker for the deployed shell, reporting the
 *  boot-asset count as each batch lands. `undefined` means no worker controls
 *  this page (native WKWebView, first install), so nothing can be pre-fetched
 *  and the reload itself remains the download. */
function refreshShellThroughServiceWorker(
  onProgress: (done: number, total: number) => void,
  retry: boolean,
): Promise<ShellMessage | undefined> {
  const controller = globalThis.navigator?.serviceWorker?.controller;
  if (!controller || typeof MessageChannel === "undefined") return Promise.resolve(undefined);
  return new Promise((resolve) => {
    const channel = new MessageChannel();
    let timer = setTimeout(() => resolve({ ok: false }), SHELL_REFRESH_TIMEOUT_MS);
    channel.port1.onmessage = (event: MessageEvent<ShellMessage>): void => {
      const message = event.data;
      clearTimeout(timer);
      if (message?.type === "progress") {
        // A download that is visibly advancing is slow, not stuck: the timeout
        // measures silence, not the whole transfer. A phone on a weak link
        // trickling in a large bundle must not be called a failure.
        timer = setTimeout(() => resolve({ ok: false }), SHELL_REFRESH_TIMEOUT_MS);
        onProgress(message.done ?? 0, message.total ?? 0);
        return;
      }
      resolve(message ?? { ok: false });
    };
    try {
      // Ask for batches explicitly. An older worker ignores the flag and still
      // answers with its single {ok}, which this handler reads the same way, so
      // a new page never hangs on a service worker that predates progress.
      controller.postMessage(
        { type: "cowboy.refresh-shell", progress: true, retry },
        [channel.port2],
      );
    } catch {
      clearTimeout(timer);
      resolve(undefined);
    }
  });
}

/** How a pending update's bits arrived.
 *  - `ready`       — cached whole; the swap needs no network at all.
 *  - `unsupported` — no service worker controls this page, so the reload is
 *                    still the download and nothing may be promised about it.
 *  - `failed`      — they are not all here; this build keeps running. */
export type UpdateDownload = "ready" | "unsupported" | "failed" | "rejected" | "abandoned";

/** How many failed starts turn "unlucky" into "broken". At this point the
 *  surface stops offering the deploy at all: a control that has already led
 *  twice to a build that does not run is not an offer, it is a trap. */
const REJECTED_ATTEMPT_LIMIT = 2;

// Fetch the deployed build without disturbing the running one. Started as soon
// as a deploy is detected: what interrupts someone is the reload, never the
// download, and paying for the bits early is what lets the swap be instant and
// survive a weak connection. Captures no per-instance state, so it lives at
// module scope.
async function downloadUpdate(
  onProgress: (done: number, total: number) => void,
  retry = false,
): Promise<UpdateDownload> {
  const refreshed = await refreshShellThroughServiceWorker(onProgress, retry);
  if (refreshed === undefined) return "unsupported";
  if (refreshed.ok === true) return "ready";
  if (refreshed.rolledBack !== true) return "failed";
  return (refreshed.attempts ?? 1) >= REJECTED_ATTEMPT_LIMIT ? "abandoned" : "rejected";
}

// Swap the running build for the downloaded one. After a `ready` download the
// navigation is answered wholly from cache, so this cannot strand the page on a
// weak connection. Without a service worker the reload IS the download, so
// every cache is cleared first as before.
async function reloadIntoUpdate(downloaded: UpdateDownload): Promise<void> {
  if (downloaded !== "ready") {
    try {
      if ("caches" in globalThis) {
        const keys = await globalThis.caches.keys();
        await Promise.all(keys.map((k) => globalThis.caches.delete(k)));
      }
    } catch {
      // non-fatal — the reload still pulls fresh content-hashed assets.
    }
  }
  globalThis.location.reload();
}

// After a download that did not finish, Desktop waits this long before its
// countdown starts again.
const UPDATE_RETRY_MS = 60_000;

export function createConnectionStore(opts: ConnectionStoreOptions): ConnectionStore {
  const { versionUrl } = opts;
  const reconnectBannerThreshold = opts.reconnectBannerThreshold ?? DEFAULT_RECONNECT_BANNER_THRESHOLD;
  const reconnectBackoffMaxMs = opts.reconnectBackoffMaxMs ?? DEFAULT_RECONNECT_BACKOFF_MAX_MS;
  const reconnectedDismissMs = opts.reconnectedDismissMs ?? DEFAULT_RECONNECTED_DISMISS_MS;

  // ─── Per-instance closure state (was module-level in liveview's store) ─────
  let banner: Banner | undefined = undefined;
  const listeners = new Set<() => void>();
  // Banner failures reset on admission; transport backoff needs stability.
  let attempts = 0;
  const backoff = createReconnectBackoff(reconnectBackoffMaxMs);
  // Whether the current outage actually surfaced the red banner — so the reopen
  // only flashes green for outages the user was told about, not a sub-threshold
  // blip.
  let outageSurfaced = false;
  let reconnectedTimer: ReturnType<typeof setTimeout> | undefined = undefined;
  // A custom probe supplies the loaded build identity. Legacy consumers sample
  // their version endpoint at startup and compare subsequent responses to it.
  let knownVersion: string | undefined = undefined;
  let versionProbe: Promise<boolean> | undefined;

  function emit(): void {
    for (const l of listeners) {
      l();
    }
  }

  function setBanner(next: Banner | undefined): void {
    if (banner?.kind === next?.kind && banner?.version === next?.version) return;
    banner = next;
    emit();
  }

  async function readVersion(trigger: string): Promise<boolean> {
    if (opts.updateProbe) {
      try {
        const result = await opts.updateProbe(trigger);
        knownVersion = result.current;
        if (result.available) setBanner({ kind: "update", version: result.available });
        else if (banner?.kind === "update") setBanner(undefined);
        return true;
      } catch {
        // A failed/offline probe says nothing about the running build.
        return false;
      }
    }
    let probed: string | undefined = undefined;
    try {
      const res = await globalThis.fetch(versionUrl, { cache: "no-store" });
      if (!res.ok) {
        return false;
      }
      ({ version: probed } = (await res.json()) as { version: string });
      if (typeof probed !== "string" || !probed) return false;
    } catch {
      return false; // network hiccup mid-probe; try again on the next trigger
    }
    if (knownVersion === undefined) {
      knownVersion = probed;
      return true;
    }
    if (probed !== knownVersion) {
      setBanner({ kind: "update", version: probed });
    }
    return true;
  }

  function probeVersion(trigger = "explicit"): Promise<boolean> {
    return versionProbe ??= readVersion(trigger).finally(() => { versionProbe = undefined; });
  }

  // Called by the app on a successful (re)open. Clears the failure count,
  // flashes green if a red banner was up, then probes for a new build first thing.
  function connectionReady(): void {
    const recovered = outageSurfaced;
    attempts = 0;
    backoff.ready();
    outageSurfaced = false;
    // Recovered from a surfaced outage → flash green, but never stomp a sticky
    // blue update banner (it outranks everything). The async probe may replace
    // the green with blue moments later.
    if (recovered && banner?.kind !== "update") {
      setBanner({ kind: "reconnected" });
      if (reconnectedTimer) {
        clearTimeout(reconnectedTimer);
      }
      reconnectedTimer = setTimeout(() => {
        reconnectedTimer = undefined;
        // Only clear if still green — don't stomp an update banner the probe
        // raised in the meantime.
        if (banner?.kind === "reconnected") {
          setBanner(undefined);
        }
      }, reconnectedDismissMs);
    }
    void probeVersion("connection_ready");
  }

  // Called by the app on close. Raises the red banner once retries have failed
  // past the threshold (never stomping a sticky update banner) and returns the
  // backoff delay the app should wait before the next attempt.
  function connectionLost(): number {
    attempts += 1;
    if (attempts >= reconnectBannerThreshold && banner?.kind !== "update") {
      outageSurfaced = true;
      setBanner({ kind: "down" });
    }
    // Probe each drop, even if reconnect never succeeds: a deployment may
    // require a new client bundle. In-flight version probes already coalesce.
    void probeVersion("connection_lost");
    return backoff.failed();
  }

  function updateAvailable(): void {
    if (opts.updateProbe) void probeVersion("update_hint");
    else setBanner({ kind: "update" });
  }

  // Probe for a new build whenever the tab returns to the foreground. An installed
  // iOS PWA resumes its frozen page instead of re-navigating, so a deploy is
  // otherwise invisible until a manual reload (and the WS may never have dropped).
  // Unlike a silent auto-refresh this only raises the (non-intrusive) update
  // banner, so it never yanks the page out from under someone mid-read/mid-listen.
  // Returns a cleanup fn for the effect.
  function watchForegroundVersion(): () => void {
    const onVisible = (): void => {
      if (globalThis.document.visibilityState === "visible") {
        void probeVersion("visibilitychange");
      }
    };
    globalThis.document.addEventListener("visibilitychange", onVisible);
    return () => globalThis.document.removeEventListener("visibilitychange", onVisible);
  }

  function subscribe(listener: () => void): () => void {
    listeners.add(listener);
    return () => {
      listeners.delete(listener);
    };
  }

  function useConnectionBanner(): Banner | undefined {
    return useSyncExternalStore(
      subscribe,
      () => banner,
      () => banner,
    );
  }

  function version(): string | undefined {
    return knownVersion;
  }

  // Start without waiting for a socket connection. Cache-first clients provide
  // updateProbe so an old cached page can detect an already-deployed update.
  void probeVersion("startup");

  return {
    connectionReady,
    connectionLost,
    updateAvailable,
    checkForUpdate: probeVersion,
    downloadUpdate,
    reloadIntoUpdate,
    watchForegroundVersion,
    useConnectionBanner,
    version,
  };
}

// Seconds the update bar counts down before reloading on its own.
const DEFAULT_UPDATE_COUNTDOWN_SECS = 3;

export interface AutoUpdateOptions {
  /** False keeps background downloads but requires a press to apply. */
  readonly automatic?: boolean;
  /** Seconds the countdown runs before the update is applied. Default 3. */
  readonly countdownSecs?: number;
  /** Whether the surface is idle enough to be replaced right now. Default: always idle. */
  readonly canApplyUpdate?: (() => boolean) | undefined;
  /** Foreground dwell required before a reload. Default 0 — no dwell. */
  readonly minVisibleMs?: number;
  /** How long to wait after a download that did not finish. Default 60 s. */
  readonly retryMs?: number;
  /** Set false on a surface that does not present the update state at all. */
  readonly enabled?: boolean;
  /** Called immediately before the page is replaced, on either road. The app
   *  uses it to write down that a swap happened, so the build that follows can
   *  be held to having started (web/src/updateAttempt.ts). */
  readonly beforeReload?: (() => void) | undefined;
}

/** A pending update, reduced to what a surface has to render. */
export interface AutoUpdateState {
  /** A deployed build is waiting for this page. */
  readonly pending: boolean;
  /** Where the update is: fetching its bits, holding them, swapping into them,
   *  or stalled with them incomplete. */
  readonly phase: UpdatePhase;
  /** 0–1 once the boot-asset count is known; `undefined` while it is not, and
   *  on a page no service worker controls — there is nothing to pre-fetch
   *  there, so a fill would be a lie. */
  readonly progress: number | undefined;
  /** A batch landed mid-download. The only case where animating a fill tells
   *  the truth: a build that was already cached jumps to 1 with nothing to
   *  narrate, and a swept progress bar there would be theatre. */
  readonly streamed: boolean;
  /** The user pressed while the bits were still coming, and the page reloads as
   *  soon as they are here. */
  readonly requested: boolean;
  /** Seconds left in the visible countdown. It only runs once `ready`. */
  readonly secs: number;
  /** The countdown is parked because the user is busy or just resumed. */
  readonly held: boolean;
  /** Press the control: take the update now, or take back the request. */
  requestUpdate(): void;
}

/** What the download has produced so far. */
interface DownloadState {
  readonly version?: string | undefined;
  /** Set once the download settles. */
  readonly result: UpdateDownload | undefined;
  readonly done: number;
  readonly total: number;
  readonly streamed: boolean;
}

const IDLE_DOWNLOAD: DownloadState = { result: undefined, done: 0, total: 0, streamed: false };

// Apply a deployed build on the page's own initiative. Every surface runs the same
// policy (docs/offline-first-sync.md §Update policy): fetch the new build the moment
// it is detected, then count down while the user is idle, rewind whenever they are
// not, and reload into the cached bits. A press only brings that reload forward —
// the page still updates on its own for anyone who never presses.
export function useAutoUpdate(store: ConnectionStore, options: AutoUpdateOptions = {}): AutoUpdateState {
  const {
    countdownSecs = DEFAULT_UPDATE_COUNTDOWN_SECS,
    automatic = true,
    canApplyUpdate,
    minVisibleMs = 0,
    retryMs = UPDATE_RETRY_MS,
    enabled = true,
    beforeReload,
  } = options;
  const banner = store.useConnectionBanner();
  const pending = enabled && banner?.kind === "update";
  const [download, setDownload] = useState<DownloadState>(IDLE_DOWNLOAD);
  // Bumped to start the download over, by the retry timer or by a press.
  const [attempt, setAttempt] = useState(0);
  const [requested, setRequested] = useState(false);
  const [reloading, setReloading] = useState(false);
  const [countdownState, setCountdown] = useState({ secs: countdownSecs, held: false, duration: countdownSecs });
  const countdown = countdownState.duration === countdownSecs
    ? countdownState : { secs: countdownSecs, held: false, duration: countdownSecs };
  const [visibleSince, setVisibleSince] = useState(() => Date.now());
  // Re-arms the one-second check even when the countdown itself did not move. A held
  // countdown rewinds to the same value, so without this the effect's dependencies
  // never change, the next timer is never scheduled, and the update stalls for the
  // rest of the page's life.
  const [recheck, setRecheck] = useState(0);
  const downloaded = download.version === banner?.version &&
    (download.result === "ready" || download.result === "unsupported");
  // Set by a press, read once by the download it starts. A ref, not state: the
  // effect must see the press that scheduled it, not the value it was rendered
  // with, and re-running on every press is exactly what we do not want.
  const retryRef = useRef(false);

  // A resumed page earns its dwell again. iOS restores a frozen PWA instead of
  // re-navigating, and its timers were paused the whole time it was away.
  useEffect(() => {
    if (minVisibleMs <= 0) return undefined;
    const onVisibility = (): void => {
      if (globalThis.document.visibilityState === "visible") setVisibleSince(Date.now());
    };
    globalThis.document.addEventListener("visibilitychange", onVisibility);
    return () => globalThis.document.removeEventListener("visibilitychange", onVisibility);
  }, [minVisibleMs]);

  // Fetch the deployed build at once. This is deliberately ungated: it costs the
  // user nothing they can feel, and it is what turns the control into a promise
  // the page can keep — press it and the swap is local, instant and offline-safe.
  useEffect(() => {
    if (!pending) {
      setDownload(IDLE_DOWNLOAD);
      setRequested(false);
      setReloading(false);
      return undefined;
    }
    let alive = true;
    const retry = retryRef.current;
    retryRef.current = false;
    setReloading(false);
    setDownload(IDLE_DOWNLOAD);
    void store.downloadUpdate((done, total) => {
      if (!alive) return;
      setDownload((current) =>
        current.result === undefined
          ? {
            result: undefined,
            done,
            total,
            streamed: current.streamed || (done > 0 && done < total),
          }
          : current
      );
    }, retry).then((result) => {
      if (alive) setDownload((current) => ({ ...current, result, version: banner?.version }));
    });
    return () => {
      alive = false;
    };
  }, [pending, banner?.version, attempt, store]);

  // An unfinished download keeps this build running and tries again later. The
  // control offers that retry immediately; this is for the page nobody is
  // watching.
  useEffect(() => {
    if (download.result !== "failed") return undefined;
    const retry = setTimeout(() => setAttempt((value) => value + 1), retryMs);
    return () => clearTimeout(retry);
  }, [download.result, retryMs]);

  // The automatic countdown. It starts only once the bits are here, so the
  // seconds it shows are the whole remaining wait and never strand the user on
  // "0s" while a download catches up.
  useEffect(() => {
    if (!pending || !downloaded || reloading || !automatic) {
      setCountdown({ secs: countdownSecs, held: !automatic, duration: countdownSecs });
      return undefined;
    }
    // 3 means three real seconds: show 3, 2, 1, then swap as the counter reaches
    // zero. Waiting for -1 made the nominal three-second countdown last four.
    if (countdown.secs <= 0) return undefined;
    const t = setTimeout(() => {
      const allowed = updateAllowed({
        idle: canApplyUpdate === undefined || canApplyUpdate(),
        visible: globalThis.document?.visibilityState !== "hidden",
        visibleForMs: Date.now() - visibleSince,
      }, minVisibleMs);
      setCountdown({ ...tickUpdateCountdown(countdown, allowed, countdownSecs), duration: countdownSecs });
      setRecheck((value) => value + 1);
    }, 1000);
    return () => clearTimeout(t);
  }, [
    pending,
    downloaded,
    reloading,
    countdown.secs,
    recheck,
    countdownSecs,
    automatic,
    canApplyUpdate,
    minVisibleMs,
    visibleSince,
  ]);

  // The one place a running build is replaced, on either road (update-policy
  // `updateReloadsNow`): the countdown ran out, or the user asked.
  useEffect(() => {
    const result = download.result;
    if (!pending || reloading || !downloaded || result === undefined) return undefined;
    if (!updateReloadsNow({ downloaded: true, requested, countedDown: automatic && countdown.secs <= 0 })) {
      return undefined;
    }
    setReloading(true);
    beforeReload?.();
    void store.reloadIntoUpdate(result);
    return undefined;
  }, [pending, reloading, downloaded, download.result, requested, countdown.secs, automatic, store, beforeReload]);

  const requestUpdate = useCallback((): void => {
    if (!pending || reloading || download.result === "abandoned") return;
    if (download.result === "rejected") {
      // "Try it again": lift this device's rejection and fetch it afresh. The
      // standing request rides along, so a build that starts this time is
      // taken without asking twice.
      retryRef.current = true;
      setRequested(true);
      setAttempt((value) => value + 1);
      return;
    }
    if (download.result === "failed") {
      // One press is both "try again" and "and then take it": nobody who asks
      // for the update wants to ask a second time once it arrives.
      setRequested(true);
      setAttempt((value) => value + 1);
      return;
    }
    setRequested((was) => !was);
  }, [pending, reloading, download.result]);

  const fraction = download.total > 0 ? Math.min(1, download.done / download.total) : undefined;
  return {
    pending,
    phase: reloading
      ? "reloading"
      : download.result === "rejected" || download.result === "abandoned" ||
          download.result === "failed"
      ? download.result
      : downloaded
      ? "ready"
      : "downloading",
    // `unsupported` never downloaded anything; it is ready to press, with
    // nothing honest to show as progress.
    progress: download.result === "ready" ? 1 : download.result === "unsupported" ? undefined : fraction,
    streamed: download.streamed,
    requested,
    secs: countdown.secs,
    held: !automatic || countdown.held,
    requestUpdate,
  };
}

// MUI palette per banner kind: an outage is a calm WARNING (yellow), not an
// alarm — the app stays fully usable offline and retries are unbounded, so red
// would overstate it. Green recovery flash; blue (info) update.
function bannerPalette(kind: BannerKind): "warning" | "success" | "info" {
  if (kind === "down") {
    return "warning";
  }
  if (kind === "reconnected") {
    return "success";
  }
  return "info";
}

/** What the bar says, and what pressing it does. `action` is absent when
 *  there is nothing to press — the swap is already under way. */
export interface BannerCopy {
  readonly text: string;
  readonly action?: string;
}

// Liveview's exact English labels. The update line narrates its phase: the
// download's progress, then the live 3→0 countdown, with the press it offers
// named separately so the bar can show it as a control rather than bury it in
// a sentence.
function bannerCopy(kind: BannerKind, update: AutoUpdateState): BannerCopy {
  if (kind === "down") {
    return { text: "Connection lost — reconnecting…" };
  }
  if (kind === "reconnected") {
    return { text: "Reconnected" };
  }
  if (update.phase === "reloading") {
    return { text: "Reloading into the new version…" };
  }
  if (update.phase === "rejected") {
    return {
      text: "The new version did not start · you are back on the one that works",
      action: "Try again",
    };
  }
  if (update.phase === "failed") {
    return { text: "New version · download paused", action: "Retry" };
  }
  if (update.phase === "downloading") {
    const percent = updatePercentLabel(update.progress, false);
    const suffix = percent === undefined ? "downloading…" : percent;
    return update.requested
      ? { text: `Reloading when ready · ${suffix}`, action: "Cancel" }
      : { text: `New version · ${suffix}` };
  }
  return {
    text: update.held ? "New version ready" : `New version ready · reloading in ${String(Math.max(0, update.secs))}s`,
    action: "Reload",
  };
}
/** The bar says what happened; this says what pressing it does.
 *
 *  A full-width tinted bar at the top of a screen already means "notice" to
 *  anyone who has used the app, so an imperative sentence inside one is not an
 *  affordance — it reads as a notice phrased oddly. An outlined pill is the
 *  shape people press. It is decoration, not a nested button: the whole bar
 *  takes the touch, so the target stays as wide as the screen and a screen
 *  reader hears one control rather than two.
 *
 *  Paint-only, like everything else that may sit over the phone's moving
 *  chrome: a border and a radius, no shadow and no transform. */
export function UpdateActionPill(
  { action, shortcut }: { readonly action: string; readonly shortcut?: string },
): ReactNode {
  return (
    <Box
      component="span"
      aria-hidden
      sx={{
        pointerEvents: "none",
        display: "inline-flex",
        alignItems: "center",
        gap: 0.5,
        ml: 0.5,
        px: 1,
        py: 0.125,
        borderRadius: 999,
        border: "1px solid",
        borderColor: "currentColor",
        fontWeight: 700,
        lineHeight: 1.5,
        whiteSpace: "nowrap",
      }}
    >
      <RefreshIcon sx={{ fontSize: "0.9375rem" }} />
      {action}
      {shortcut !== undefined && (
        // A keyboard surface names its key inside the pill, in the bar's own
        // contrast colour: a theme keycap would vanish on the tinted bar.
        <Box
          component="kbd"
          sx={{
            ml: 0.25,
            px: 0.5,
            borderRadius: 0.75,
            border: "1px solid",
            borderColor: "currentColor",
            fontFamily: "inherit",
            fontSize: "0.75rem",
            fontWeight: 800,
            letterSpacing: "0.12em",
            lineHeight: 1.35,
            opacity: 0.9,
          }}
        >
          {shortcut}
        </Box>
      )}
    </Box>
  );
}

export interface ConnectionBannerProps {
  readonly automatic?: boolean;
  readonly store: ConnectionStore;
  /** Seconds the update bar counts down before reloading. Default 3. */
  readonly countdownSecs?: number;
  /** Which banner kinds this surface renders. Default: all three. An app that
   *  presents connectivity elsewhere (a status pill) keeps only `update`. */
  readonly kinds?: readonly BannerKind[];
  /** Whether the pending update may reload the page right now. While it
   *  answers false the countdown holds at its start and the label says so; the
   *  reload happens only after the gate has stayed open for the whole count. */
  readonly canApplyUpdate?: () => boolean;
  /** See AutoUpdateOptions.beforeReload. */
  readonly beforeReload?: () => void;
  /** A keyboard surface's key for the bar's action, shown in its pill. The
   *  bar is marked `data-update-action` so that surface's command can press
   *  it; the app owns the binding. */
  readonly shortcut?: string;
}

// Full-width overlay bar tracking the app's socket + build version. All three
// states are the SAME bar — `position: fixed` keeps it on top of everything and
// out of the layout flow, so it never pushes content down or disturbs whatever
// the user is doing:
//   - red "down"          — a sustained reconnect failure (spinner);
//   - green "reconnected"  — recovery, auto-dismissed (check);
//   - blue "update"        — a redeploy was detected; the bar fills with the
//                            download, counts 3→0 and reloads into the new
//                            build on its own.
// The two informational states never eat taps meant for the chrome underneath.
// The update state is the exception: the whole bar is the control, which is why
// it is the one that may be pressed — a full-width target needs no aim, and
// pressing it only brings forward a reload that was coming anyway.
export function ConnectionBanner(props: ConnectionBannerProps): ReactNode {
  const { store, countdownSecs = DEFAULT_UPDATE_COUNTDOWN_SECS, automatic = true, kinds, canApplyUpdate, beforeReload, shortcut } = props;
  const rawBanner = store.useConnectionBanner();
  const banner = rawBanner !== undefined && kinds !== undefined && !kinds.includes(rawBanner.kind)
    ? undefined
    : rawBanner;
  // One shared policy drives every surface: the countdown runs while the user is
  // idle and rewinds whenever they are not, then the page reloads itself.
  const update = useAutoUpdate(store, {
    countdownSecs,
    automatic,
    canApplyUpdate,
    beforeReload,
    enabled: kinds === undefined || kinds.includes("update"),
  });

  if (!banner) {
    return null;
  }
  // Twice is not bad luck. There is nothing useful left to say or offer, and a
  // bar that cannot help is worse than no bar.
  if (banner.kind === "update" && update.phase === "abandoned") {
    return null;
  }

  const palette = update.phase === "rejected" && banner.kind === "update"
    ? "warning"
    : bannerPalette(banner.kind);
  const copy = bannerCopy(banner.kind, update);
  const label = copy.action === undefined ? copy.text : `${copy.text}. ${copy.action}`;
  const isUpdate = banner.kind === "update";

  // All downloads share the hairline, including requested updates and retries.
  if (isUpdate && updateShowsHairline(update.phase)) {
    return (
      <Box
        aria-hidden
        sx={(theme) => ({
          position: "fixed",
          top: "var(--cowboy-system-top-clearance, env(safe-area-inset-top, 0px))",
          left: 0,
          right: 0,
          height: 3,
          pointerEvents: "none",
          zIndex: theme.zIndex.tooltip + 1,
          ...updateHairlineSx(
            (opacity: number) => alpha(theme.palette.info.main, opacity),
            updateFillShare(update.phase, update.progress),
            update.streamed,
            true,
          ),
        })}
      />
    );
  }
  const busy = update.phase === "reloading" ||
    (update.phase === "downloading" && update.progress === undefined);
  const barSx: SxProps<Theme> = (theme) => ({
    position: "fixed",
    top: 0,
    left: 0,
    right: 0,
    width: "100%",
    display: "flex",
    alignItems: "center",
    justifyContent: "center",
    gap: 1,
    px: 2,
    py: 0.75,
    // Owns the notch when shown (it's the topmost element).
    pt: "calc(var(--cowboy-system-top-clearance, env(safe-area-inset-top, 0px)) + 6px)",
    backgroundColor: theme.palette[palette].main,
    color: theme.palette[palette].contrastText,
    fontSize: "0.8125rem",
    fontWeight: 500,
    pointerEvents: isUpdate ? "auto" : "none",
    zIndex: theme.zIndex.tooltip + 1,
    ...(isUpdate
      ? updateFillSx(
        theme.palette[palette].main,
        theme.palette[palette].dark,
        updateFillShare(update.phase, update.progress),
        update.streamed,
        true,
      )
      : {}),
  });
  const content = (
    <>
      {banner.kind === "down" && <CircularProgress size={14} color="inherit" thickness={5} />}
      {banner.kind === "reconnected" && <CheckIcon sx={{ fontSize: "1.125rem" }} />}
      {isUpdate && busy && <CircularProgress size={14} color="inherit" thickness={5} />}
      <span>{copy.text}</span>
      {copy.action !== undefined && (
        <UpdateActionPill
          action={copy.action}
          {...(isUpdate && shortcut !== undefined ? { shortcut } : {})}
        />
      )}
    </>
  );

  if (isUpdate) {
    return (
      <ButtonBase
        aria-live="polite"
        aria-label={label}
        // No ripple: the bar is its own progress fill, and a ripple would lay a
        // second animated layer over it. The press already answers in the
        // label, which is the feedback that means anything here.
        disableRipple
        disabled={update.phase === "reloading"}
        data-update-action={copy.action !== undefined && update.phase !== "reloading"
          ? copy.action
          : undefined}
        onClick={update.requestUpdate}
        sx={barSx}
      >
        {content}
      </ButtonBase>
    );
  }
  return (
    <Box role="status" aria-live="polite" sx={barSx}>
      {content}
    </Box>
  );
}
