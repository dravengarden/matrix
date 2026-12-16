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
import { recoverLatestBundle } from "./bundleRecovery";
import { isModuleLoadError } from "./moduleRecovery";
import {
  rollbackToPreviousBuild,
  rolledBackNavigationUrl,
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
  readonly recoveryFailed: boolean;
}

export class AppErrorBoundary extends Component<{ children: ReactNode }, State> {
  override state: State = {
    error: undefined,
    recovering: false,
    recoveryFailed: false,
  };

  static getDerivedStateFromError(error: Error): State {
    return { error, recovering: false, recoveryFailed: false };
  }

  private readonly recover = async (force: boolean): Promise<void> => {
    if (this.state.recovering) return;
    this.setState({ recovering: true, recoveryFailed: false });
    const navigating = await recoverLatestBundle(force);
    if (!navigating) {
      this.setState({ recovering: false, recoveryFailed: true });
    }
  };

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
    if (updateSwapInFlight(globalThis.localStorage)) {
      void this.rollBack();
      return;
    }
    if (isModuleLoadError(error)) void this.recover(false);
  }

  private readonly rollBack = async (): Promise<void> => {
    if (this.state.recovering) return;
    this.setState({ recovering: true, recoveryFailed: false });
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
    markClientReloadIntent("update_crash_rollback", result.version);
    globalThis.location.replace(rolledBackNavigationUrl(globalThis.location.href, Date.now()));
  };

  override render(): ReactNode {
    const { error, recovering, recoveryFailed } = this.state;
    if (!error) {
      return this.props.children;
    }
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
          Something went wrong
        </Typography>
        <Typography variant="body2" sx={{ maxWidth: 480, opacity: 0.9, wordBreak: "break-word" }}>
          {error.message || "The app hit an unexpected error and couldn’t render."}
        </Typography>
        {recoveryFailed && (
          <Typography variant="body2" sx={{ maxWidth: 480, opacity: 0.9 }}>
            The latest app bundle is not ready yet. Check the connection and retry.
          </Typography>
        )}
        <Button
          variant="contained"
          color="inherit"
          disabled={recovering}
          onClick={() => void this.recover(true)}
          sx={{ mt: 1, color: "error.main", fontWeight: 600 }}
        >
          {recovering ? "Checking update…" : recoveryFailed ? "Retry update" : "Update & reload"}
        </Button>
      </Box>
    );
  }
}
