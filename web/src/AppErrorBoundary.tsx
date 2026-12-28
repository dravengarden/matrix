// AppErrorBoundary — the LAST line of defense against a blank white screen.
//
// React unmounts the ENTIRE tree if any component throws during render with no
// boundary above it — which renders as a blank white page, indistinguishable
// from "the backend is down". cowboy had no top-level boundary (only the
// per-tool `ToolBoundary` in tools/registry.tsx), so a single render bug
// anywhere outside a tool card whited out the whole app. This catches that and
// degrades to a red error card with a reload, so a render crash looks like a
// crash (and stays recoverable) instead of a mystery white screen.
//
// Scope note: an ErrorBoundary only catches errors thrown during React's
// render/commit. It does NOT catch async/event-handler errors or a dead backend
// — those are handled by the WS layer's reconnect + the red ConnectionBanner.
// The two together cover the white-screen surface: this for render crashes, the
// banner for connectivity.

import { Box, Button, Typography } from "@mui/material";
import { Component, type ErrorInfo, type ReactNode } from "react";
import { BootSkeleton } from "./BootSkeleton";
import { cleanRestart, recoverLatestBundle } from "./bundleRecovery";
import { offersCleanRestart, readCrashRecovery, recoveryProbeDelayMs } from "./crashRecovery";
import { isModuleLoadError } from "./moduleRecovery";
import {
  rollbackToPreviousBuild,
  rolledBackNavigationUrl,
  settleUpdateAttempt,
  updateSwapInFlight,
} from "./updateAttempt";
import {
  CRASH_INCIDENT_SEVERITY,
  markClientReloadIntent,
  reportClientIncident,
  reportClientLog,
} from "./observability";

interface State {
  readonly error: Error | undefined;
  readonly recovering: boolean;
  /** Matrix is unreachable; the card keeps probing and reloads by itself. */
  readonly waiting: boolean;
  /** Reloads by itself did not help. Only then a missing part is an error. */
  readonly exhausted: boolean;
  readonly loadedPercent: number;
  readonly cleaning: "idle" | "running" | "failed";
  readonly cleanPercent: number;
}

const IDLE = { recovering: false, waiting: false, exhausted: false, loadedPercent: 0, cleaning: "idle", cleanPercent: 0 } as const;

export class AppErrorBoundary extends Component<{ children: ReactNode }, State> {
  override state: State = { error: undefined, ...IDLE };
  private probeTimer: ReturnType<typeof setTimeout> | undefined;
  private probeFailures = 0;
  private probing = false;
  // A press or a clean restart owns the next navigation; a probe that was
  // already in flight must not replace it.
  private pressed = false;

  static getDerivedStateFromError(error: Error): State {
    return { error, ...IDLE };
  }

  private readonly recover = async (force: boolean): Promise<void> => {
    if (force) this.pressed = true;
    else if (this.probing || this.pressed) return;
    clearTimeout(this.probeTimer);
    this.probing = !force;
    // A background probe keeps the waiting card still instead of flickering.
    if (force || !this.state.waiting) this.setState({ recovering: true });
    const result = await recoverLatestBundle(
      force,
      () => !force && this.pressed,
      (done, total) => this.setState({ loadedPercent: Math.min(100, Math.floor((done / total) * 100)) }),
    );
    if (!force) this.probing = false;
    if (result === "navigating") return;
    if (this.pressed) return;
    this.setState({ recovering: false, waiting: result === "unavailable", exhausted: result === "exhausted" });
    if (result === "unavailable") this.scheduleProbe();
  };

  private readonly scheduleProbe = (delayMs = recoveryProbeDelayMs(this.probeFailures++)): void => {
    clearTimeout(this.probeTimer);
    this.probeTimer = setTimeout(() => void this.recover(false), delayMs);
  };

  private readonly probeNow = (): void => {
    if (this.state.waiting && globalThis.document.visibilityState === "visible") {
      this.scheduleProbe(0);
    }
  };

  private readonly restartClean = async (): Promise<void> => {
    if (this.state.cleaning === "running" || !this.state.error) return;
    this.pressed = true;
    clearTimeout(this.probeTimer);
    this.setState({ cleaning: "running", cleanPercent: 0 });
    // A missing module says nothing about the open screen, so keep it.
    const restarted = await cleanRestart(!isModuleLoadError(this.state.error), (done, total) => {
      this.setState({ cleanPercent: Math.min(100, Math.floor((done / total) * 100)) });
    });
    if (restarted) return;
    this.pressed = false;
    this.setState({ cleaning: "failed" });
    if (this.state.waiting) this.scheduleProbe();
  };

  override componentDidMount(): void {
    globalThis.addEventListener("online", this.probeNow);
    globalThis.addEventListener("pageshow", this.probeNow);
    globalThis.document.addEventListener("visibilitychange", this.probeNow);
  }

  override componentWillUnmount(): void {
    clearTimeout(this.probeTimer);
    globalThis.removeEventListener("online", this.probeNow);
    globalThis.removeEventListener("pageshow", this.probeNow);
    globalThis.document.removeEventListener("visibilitychange", this.probeNow);
  }

  override componentDidCatch(error: Error, info: ErrorInfo): void {
    // Keep the stack in the console for a dev/remote-debug session; the card
    // below only shows the message (a full stack is noise for the user).
    // eslint-disable-next-line no-console
    console.error("AppErrorBoundary caught a render error", error, info.componentStack);
    const componentStack = info.componentStack?.slice(0, 512) ?? "";
    reportClientLog("error", "react_render_error", error, {
      component_stack: componentStack,
    });
    reportClientIncident("client_render_failure", CRASH_INCIDENT_SEVERITY, error, {
      component_stack: componentStack,
    });
    // Which way is safety? The established recovery goes FORWARD to the
    // deployed build, because the usual crash is a stale window asking for a
    // chunk that a deploy removed. But when the page is a swap that has not
    // signed off yet, the deployed build is the thing that just crashed, and
    // going forward means landing on it again. Then safety is BACKWARD: the
    // previous build is still whole in cache, and it is the one known to run.
    //
    // A chunk that could not be fetched is not that evidence. It says the
    // server was unreachable, as it is while a deploy restarts the Controller,
    // and going backward would reject a good build.
    if (isModuleLoadError(error)) {
      void this.recover(false);
      return;
    }
    if (updateSwapInFlight(globalThis.localStorage)) void this.rollBack();
  }

  private readonly rollBack = async (): Promise<void> => {
    if (this.state.recovering) return;
    this.setState({ recovering: true });
    reportClientLog(
      "error",
      "client_update_crash_rollback",
      "A freshly updated Matrix build crashed; rolling back",
    );
    const result = await rollbackToPreviousBuild();
    if (!result.ok) {
      // No cached predecessor. Fall back to the ordinary forward recovery,
      // which at least retries the deployed build over the network. Release
      // the rollback's in-flight flag before entering the recovery owner.
      this.setState({ recovering: false }, () => void this.recover(false));
      return;
    }
    // The swap is settled. Left behind, its marker makes the restored build
    // look like a second failed start and roll back again.
    settleUpdateAttempt();
    markClientReloadIntent("update_crash_rollback", result.version);
    globalThis.location.replace(rolledBackNavigationUrl(globalThis.location.href, Date.now()));
  };

  override render(): ReactNode {
    const { error, recovering, waiting, exhausted, loadedPercent, cleaning, cleanPercent } = this.state;
    if (!error) {
      return this.props.children;
    }
    if (isModuleLoadError(error) && !exhausted) {
      // A part of the app is still on its way. That is slow, not broken.
      return (
        <BootSkeleton>
          <span role="status">
            {waiting
              ? "Waiting for the connection. Matrix opens by itself."
              : loadedPercent > 0
              ? `Loading Matrix… ${String(loadedPercent)}%`
              : "Loading Matrix…"}
          </span>
          {waiting && <Button size="small" onClick={() => void this.recover(true)}>Try now</Button>}
        </BootSkeleton>
      );
    }
    const cleanable = offersCleanRestart(readCrashRecovery());
    return (
      <Box
        role="alert"
        sx={{
          position: "fixed",
          inset: 0,
          display: "flex",
          flexDirection: "column",
          alignItems: "center",
          justifyContent: "center",
          gap: 2,
          p: 3,
          textAlign: "center",
          // Same red as the ConnectionBanner's "down" state, so a render crash
          // reads as the same severity as a lost connection.
          bgcolor: "error.main",
          color: "error.contrastText",
          // Owns the notch (it's a full-screen takeover).
          pt: "calc(var(--matrix-system-top-clearance, var(--cowboy-system-top-clearance)) + 24px)",
        }}
      >
        <Typography variant="h6" fontWeight={600}>
          {waiting ? "Waiting for the connection" : "Something went wrong"}
        </Typography>
        <Typography variant="body2" sx={{ maxWidth: 480, opacity: 0.9, wordBreak: "break-word" }}>
          {waiting
            ? "Part of the app could not be loaded. Matrix reopens by itself once it can be reached."
            : error.message || "The app hit an unexpected error and couldn’t render."}
        </Typography>
        <Button
          variant="contained"
          color="inherit"
          disabled={recovering || cleaning === "running"}
          onClick={() => void this.recover(true)}
          sx={{ mt: 1, color: "error.main", fontWeight: 600 }}
        >
          {recovering ? "Checking update…" : waiting ? "Retry update" : "Update & reload"}
        </Button>
        {cleanable && (
          <>
            <Button
              variant="outlined"
              color="inherit"
              disabled={cleaning === "running"}
              onClick={() => void this.restartClean()}
            >
              {cleaning === "running" ? `Downloading Matrix… ${String(cleanPercent)}%` : "Clean restart"}
            </Button>
            <Typography variant="body2" sx={{ maxWidth: 480, opacity: 0.9 }}>
              {cleaning === "failed"
                ? "Matrix could not be downloaded, so nothing was changed. Check the connection and try again."
                : "Downloads the app again. Unsent messages and drafts are kept."}
            </Typography>
          </>
        )}
      </Box>
    );
  }
}
