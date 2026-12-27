import { Add } from "@mui/icons-material";
import { Button, Typography } from "@mui/material";
import type React from "react";
import { type ComponentProps, lazy, memo, useCallback, useMemo, useState } from "react";
import { AskedSessionNotice } from "../askedSessionNotice";
import type { SettingsProductFocus } from "../appSettings";
import { ExploreTranscript } from "../explore/ExploreSurface";
import { resolveProjectionAnchor, useExploreSessionState } from "../explore/exploreStore";
import { currentConfigOptionName, providerConfigOptions } from "../providerConfigOptions";
import type { ConfigOption, Envelope, Status } from "../protocol";
import type { ProviderSettingsTarget, SettingsTab } from "../SettingsShell";
import { useSessionSwitchCommit } from "./useSessionSwitchMonitoring";
import { useAppSessionDetailSlice } from "./useAppChromeStore";
import { Transcript } from "../Transcript";
import { DesktopShortcut } from "../desktop/commands/DesktopKeycap";
import { DESKTOP_SHORTCUTS } from "../desktop/commands/workspaceShortcuts";
import { ComposerRecovery } from "../PutBackButton";
import { desktopPaneCollapseModule, loadDesktopPaneCollapse } from "../SessionList";
import { sessionProjectLabel } from "../sessionProject";
import { useSurfaceProfile } from "../surface/SurfaceProfile";
import { markUpdateSwapping } from "../updateAttempt";

export function markDesktopUpdateSwapping(): void {
  markUpdateSwapping(globalThis.localStorage, "unknown", Date.now());
}

export const DesktopCommandHost = lazy(async () => {
  const module = await import("../desktop/commands/DesktopCommandHost");
  return { default: module.DesktopCommandHost };
});
export const DesktopStatusLine = lazy(async () => {
  const module = await import("../desktop/DesktopStatusLine");
  return { default: module.DesktopStatusLine };
});
export const DesktopTabStrip = lazy(async () => {
  const module = await import("../desktop/DesktopTabStrip");
  return { default: module.DesktopTabStrip };
});
export const DesktopTopBarControls = lazy(async () => {
  const module = await import("../desktop/DesktopTopBarControls");
  return { default: module.DesktopTopBarControls };
});
export const DesktopComposer = lazy(async () => {
  const module = await import("../desktop/DesktopComposer");
  return { default: module.DesktopComposer };
});

export const DesktopWorkspace = lazy(async () => {
  const module = await import("../desktop/DesktopWorkspace");
  return { default: module.DesktopWorkspace };
});
export const DesktopRegionShortcut = lazy(async () => {
  const module = await import("../desktop/DesktopRegionShortcut");
  return { default: module.DesktopRegionShortcut };
});

const LazyDesktopSessionsRail = lazy(async () => {
  const module = await loadDesktopPaneCollapse();
  return { default: module.DesktopSessionsRail };
});
export function DesktopSessionsRail(
  props: ComponentProps<typeof LazyDesktopSessionsRail>,
): React.JSX.Element {
  // Fixed at mount: swapping component types later would remount the rail.
  const [Rail] = useState(
    () => desktopPaneCollapseModule?.DesktopSessionsRail ?? LazyDesktopSessionsRail,
  );
  return <Rail {...props} />;
}
export const DesktopSplitterHint = lazy(async () => {
  const module = await import("../desktop/DesktopSplitterHint");
  return { default: module.DesktopSplitterHint };
});

// The activity bar's entries need about 12.5rem with their slots; below 13rem
// (a narrow sidebar at a large font size) they keep only their glyphs.
export const SESSIONS_ACTIVITY_SLOT_FIT_SX = {
  containerType: "inline-size",
  "@container (max-width: 13rem)": {
    "& .matrix-sidebar-slot": { display: "none !important" },
  },
} as const;
export const DesktopRailGlobalActions = lazy(async () => {
  const module = await import("../desktop/DesktopGlobalActions");
  return { default: module.DesktopRailGlobalActions };
});
export const DesktopExtensionsActivity = lazy(async () => {
  const module = await import("../desktop/DesktopGlobalActions");
  return { default: module.DesktopExtensionsActivity };
});
export const DesktopSettingsAction = lazy(async () => {
  const module = await import("../desktop/DesktopGlobalActions");
  return { default: module.DesktopSettingsAction };
});

export const EMPTY_CONFIG_OPTIONS: ConfigOption[] = [];

export function EmptyWorkspaceState({
  onNewSession,
}: {
  onNewSession: () => void;
}): React.JSX.Element {
  const desktop = useSurfaceProfile().kind === "desktop";
  return (
    <>
      <Typography color="text.secondary">No session selected.</Typography>
      <Button variant="contained" startIcon={<Add />} onClick={onNewSession}>
        Create
        {desktop && <DesktopShortcut shortcut={DESKTOP_SHORTCUTS.newSession} quiet />}
      </Button>
    </>
  );
}

export const EMPTY_TRANSCRIPT_TIMELINE: Envelope[] = [];

export const StoreTranscript = memo(function StoreTranscript({
  sessionId,
  status,
  provider,
  cwd,
  topInset,
  bottomInset,
  onScrollableChange,
  desktopNavigation,
}: {
  sessionId: string;
  status: Status;
  provider: string;
  cwd: string;
  topInset: string;
  bottomInset: string;
  onScrollableChange?: ((scrollable: boolean) => void) | undefined;
  desktopNavigation: boolean;
}): React.JSX.Element {
  const surface = useSurfaceProfile();
  // Streaming changes only this boundary. Keeping the three high-frequency
  // store slices out of App prevents every ACP chunk from re-running the
  // navigation, sheets, composer shell and glass layout while preserving the
  // Transcript's established render cadence and exact visual behaviour.
  const { timeline, hydrated, connected, session, rawConfigOptions } = useAppSessionDetailSlice(sessionId);
  useSessionSwitchCommit(sessionId, hydrated);
  const anchorRestored = useCallback(() => resolveProjectionAnchor(sessionId), [sessionId]);
  const configOptions = useMemo(() => providerConfigOptions(provider, rawConfigOptions), [provider, rawConfigOptions]);
  const model = configOptions.find((option) => option.id === "model");
  const reasoning = configOptions.find(
    (option) => option.id === "effort" || option.id === "reasoning_effort",
  );
  const emptyContext = {
    provider,
    providerVersion: session?.provider_version,
    providerDigest: session?.provider_generation_digest,
    project: session ? sessionProjectLabel(session) : null,
    machine: session?.machine_id ?? null,
    model: currentConfigOptionName(model),
    reasoning: currentConfigOptionName(reasoning),
  };
  const { projection, transitionAnchorKey } = useExploreSessionState(sessionId);

  // A row no list has carries no provider: see `askedRow`.
  if (provider === "") {
    return <AskedSessionNotice sessionId={sessionId} topInset={topInset} bottomInset={bottomInset} />;
  }

  // Only the session's own transcript, whose Composer is reachable, offers
  // Back to Prompt; a view-only system session has none.
  return (
    <ComposerRecovery.Provider value={!session?.system}>
      {projection === "explore" ? (
        <ExploreTranscript
          desktop={desktopNavigation}
          sessionId={sessionId}
          timeline={timeline ?? EMPTY_TRANSCRIPT_TIMELINE}
          status={status}
          provider={provider}
          providerVersion={session?.provider_version}
          providerDigest={session?.provider_generation_digest}
          cwd={cwd}
          loading={!hydrated}
          connected={connected}
          topInset={topInset}
          bottomInset={bottomInset}
          onScrollableChange={onScrollableChange}
        />
      ) : (
        <Transcript
          key={sessionId}
          desktopNavigation={desktopNavigation}
          seedHistoryWindow={desktopNavigation}
          sessionId={sessionId}
          timeline={timeline ?? EMPTY_TRANSCRIPT_TIMELINE}
          status={status}
          provider={provider}
          providerVersion={session?.provider_version}
          providerDigest={session?.provider_generation_digest}
          cwd={cwd}
          loading={!hydrated}
          connected={connected}
          emptyContext={emptyContext}
          topInset={topInset}
          bottomInset={bottomInset}
          onScrollableChange={onScrollableChange}
          // A short phone transcript belongs beside the composer: the next
          // action and its context stay in one thumb-sized region. On a tall
          // tablet that same bottom anchor creates a conspicuous empty upper
          // half, so tablet History follows the document-like Desktop/Page
          // treatment and starts below the top chrome instead.
          shortContentAtTop={desktopNavigation || surface.kind === "tablet"}
          restoreAnchorKey={transitionAnchorKey}
          onAnchorRestored={anchorRestored}
        />
      )}
    </ComposerRecovery.Provider>
  );
});

export type SettingsControllerHandle = {
  open: (
    tab: SettingsTab,
    section?: SettingsProductFocus,
    providerTarget?: ProviderSettingsTarget,
  ) => void;
};
