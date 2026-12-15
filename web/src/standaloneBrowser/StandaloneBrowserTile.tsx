import { useMachineNames } from "./useMachineNames";
/** A standalone Machine browser (chg-9c8gx3) in a workspace or mobile sheet.
 * The compact Desktop header and touch toolbar both name the browser and
 * Machine and use the browser's own stream route.
 * With focus in the remote frame every key belongs to the page; the release
 * chord returns focus to Matrix. Closing the tab only detaches: the Machine
 * hibernates the browser after its grace and keeps its profile. */
import { CloseRounded, OpenInBrowserOutlined, SwapHorizOutlined } from "@mui/icons-material";
import { Box, Stack, TextField, Typography } from "@mui/material";
import { lazy, Suspense, useCallback, useEffect, useRef, useState } from "react";
import { DESKTOP_SHORTCUTS } from "../desktop/commands/workspaceShortcuts";
import {
  type BrowserStateEvent,
  type BrowserTarget,
  browserViewport,
  standaloneBrowserEndpoint,
} from "../machineBrowser/api";
import { resumeHiddenStandalone } from "./resumeHidden";
import { useViewerVisibility } from "../machineBrowser/viewerVisibility";
import { isBrowserRelease } from "../machineBrowser/desktopBrowserLayout";
import { releaseLabel } from "../machineBrowser/DesktopBrowserModal";
import { useSurfaceProfile } from "../surface/SurfaceProfile";
import { devicePortrait, useTouchInput } from "../machineBrowser/inputProfile";
import { AccountBrowserTile } from "./AccountBrowserTile";
import { indexDestination, machineName } from "./destination";
import { leaveBrowserWorkspace } from "./route";
import { DesktopBrowserActions } from "../machineBrowser/DesktopBrowserActions";
import { StandaloneBrowserTouch, useStandaloneChrome } from "./StandaloneBrowserTouch";
import { isMac } from "../platform";
import { ChromeAction, Notice, uiSize } from "../ui";
import {
  StandaloneBrowserError,
  hibernateBrowser,
  navigateBrowser,
  normalizeStartUrl,
  openBrowser,
  readBrowserState,
} from "./api";
import { refreshBrowsersSoon, useStandaloneBrowsers } from "./store";
import { documentNotice } from "../documents/DocumentNotifications";

const MachineBrowserViewer = lazy(() => import("../machineBrowser/MachineBrowserViewer"));

type Phase =
  | { readonly kind: "hidden" | "checking"; readonly machine: string }
  | { readonly kind: "idle" }
  | { readonly kind: "opening" }
  | {
      readonly kind: "open";
      readonly target: BrowserTarget;
      readonly takeover: boolean;
      readonly generation: number;
    }
  | { readonly kind: "ended"; readonly message: string; readonly resumable: boolean };

const START_PAGE_NOTICE: Record<string, string> = {
  failed: "The start page could not be opened.",
  uncertain: "The start page may not have opened.",
};

/** The browser release chord returns focus from the remote frame to `target`. */
function releaseTo(target: React.RefObject<HTMLElement | null>) {
  return (event: React.KeyboardEvent): void => {
    if (!isBrowserRelease(event.nativeEvent, DESKTOP_SHORTCUTS.browserRelease, isMac)) return;
    event.preventDefault();
    event.stopPropagation();
    target.current?.focus();
  };
}

function failed(error: unknown): void {
  documentNotice(errorText(error));
}

function errorText(error: unknown): string {
  return error instanceof Error ? error.message : "The browser request failed.";
}

function useStandaloneViewer(id: string, touch: boolean) {
  const browsers = useStandaloneBrowsers();
  const row =
    browsers.status === "ready"
      ? browsers.list.browsers.find((item) => item.browser_id === id)
      : undefined;
  const [phase, setPhase] = useState<Phase>({ kind: "idle" });
  const [notice, setNotice] = useState<string | null>(null);
  const frameRef = useRef<HTMLDivElement | null>(null);
  const generation = useRef(0);

  const open = useCallback(
    async (takeover: boolean) => {
      const frame = frameRef.current?.getBoundingClientRect();
      setPhase({ kind: "opening" });
      setNotice(null);
      try {
        const opened = await openBrowser(
          id,
          browserViewport(frame?.width ?? 1280, frame?.height ?? 800, {
            touch,
            portrait: devicePortrait(),
          }),
        );
        generation.current += 1;
        setPhase({
          kind: "open",
          target: { machine_id: opened.machine_id, instance: opened.state.instance },
          takeover,
          generation: generation.current,
        });
        const startPage = opened.start_page ? START_PAGE_NOTICE[opened.start_page] : undefined;
        if (startPage) setNotice(startPage);
      } catch (error) {
        setPhase({
          kind: "ended",
          message: errorText(error),
          resumable: !(error instanceof StandaloneBrowserError) || error.status >= 500,
        });
      }
      refreshBrowsersSoon();
    },
    [id, touch],
  );

  const ready = row !== undefined && !row.deleting;
  useViewerVisibility(
    frameRef,
    ready,
    () => {
      if (phase.kind !== "open") return false;
      setPhase({ kind: "hidden", machine: phase.target.machine_id });
      return true;
    },
    () => {
      if (phase.kind === "hidden") setPhase({ ...phase, kind: "checking" });
    },
  );
  useEffect(() => {
    if (ready && phase.kind === "idle") open(false).catch(failed);
  }, [open, phase.kind, ready]);

  const onState = useCallback((state: BrowserStateEvent) => {
    if (state.state === "hibernated") refreshBrowsersSoon();
  }, []);
  const onEnded = useCallback((message: string, resumable: boolean) => {
    setPhase({ kind: "ended", message, resumable });
    refreshBrowsersSoon();
  }, []);

  useEffect(() => {
    if (!ready || phase.kind !== "checking") return;
    const abort = new AbortController();
    const signal = AbortSignal.any([abort.signal, AbortSignal.timeout(15_000)]);
    readBrowserState(id, phase.machine, signal).then(
      (state) => {
        if (abort.signal.aborted) return;
        const step = resumeHiddenStandalone(state);
        if (step === "attach" && state) {
          generation.current += 1;
          setPhase({
            kind: "open",
            target: { machine_id: phase.machine, instance: state.instance },
            generation: generation.current,
            takeover: false,
          });
        } else if (step === "open") {
          open(false).catch(failed);
        } else {
          onEnded("The browser could not resume automatically.", true);
        }
      },
      (error: unknown) => {
        if (!abort.signal.aborted) onEnded(errorText(error), true);
      },
    );
    return () => abort.abort();
  }, [ready, phase, id, onEnded, open]);

  const hibernate = () => {
    if (phase.kind !== "open") return;
    hibernateBrowser(id, phase.target).finally(refreshBrowsersSoon).catch(failed);
    onEnded("The browser was hibernated.", true);
  };

  return {
    browsers,
    row,
    phase,
    ready,
    frameRef,
    notice,
    setNotice,
    onState,
    onEnded,
    open,
    hibernate,
  };
}

export function StandaloneBrowserTile({ id }: { id: string }): React.JSX.Element {
  return id.startsWith("brw-") ? <GeneralBrowserTile id={id} /> : <AccountBrowserTile id={id} />;
}

function GeneralBrowserTile({ id }: { id: string }) {
  const names = useMachineNames();
  const mobile = useSurfaceProfile().kind !== "desktop";
  const touch = useTouchInput(mobile);
  const compact = !mobile && !touch;
  const {
    browsers,
    row,
    phase,
    ready,
    frameRef,
    notice,
    setNotice,
    onState,
    onEnded,
    open,
    hibernate,
  } = useStandaloneViewer(id, touch);
  const [address, setAddress] = useState("");
  const tools = useStandaloneChrome(id, compact && phase.kind === "open" ? phase : undefined);
  const headerRef = useRef<HTMLDivElement | null>(null);
  const go = async () => {
    const url = normalizeStartUrl(address);
    if (!url || phase.kind !== "open") {
      setNotice("Use an https:// address.");
      return;
    }
    try {
      await navigateBrowser(id, phase.target, url);
      setAddress("");
    } catch (error) {
      setNotice(errorText(error));
    }
  };

  const missing = browsers.status === "ready" && !row;
  const unavailable = browsers.status === "unavailable";
  const close = !compact && (
    <ChromeAction label="Close browser" icon={<CloseRounded />} onClick={leaveBrowserWorkspace} />
  );
  if (missing || unavailable) {
    return (
      <Stack>
        {close}
        <Notice tone="warning">
          {missing ? "This browser no longer exists." : "Browsers are unavailable."}
        </Notice>
      </Stack>
    );
  }
  const label = row?.label ?? "Browser";
  const indexed =
    browsers.status === "ready"
      ? browsers.index?.find((item) => item.origin === "general" && item.id === id)
      : undefined;
  const machine = indexed
    ? indexDestination(indexed, names)
    : machineName(row?.machine_id ?? "", names);
  return (
    <Box
      data-standalone-browser={id}
      onKeyDownCapture={compact ? releaseTo(headerRef) : undefined}
      sx={{ flex: 1, minHeight: 0, display: "flex", flexDirection: "column" }}
    >
      {phase.kind !== "open" && close}
      {compact && (
        <BrowserTileHeader
          headerRef={headerRef}
          title={`Browser · ${label}`}
          machine={machine}
          address={address}
          setAddress={setAddress}
          open={phase.kind === "open"}
          onGo={() => go().catch(failed)}
          tools={tools}
          onHibernate={phase.kind === "open" ? hibernate : undefined}
        />
      )}
      {notice && <Notice tone="warning">{notice}</Notice>}
      <Box ref={frameRef} sx={{ flex: 1, minHeight: 0, display: "flex", position: "relative" }}>
        {phase.kind === "open" ? (
          <Suspense fallback={null}>
            {compact ? (
              <MachineBrowserViewer
                key={phase.generation}
                account={id}
                endpoint={standaloneBrowserEndpoint(id)}
                target={phase.target}
                takeover={phase.takeover}
                touch={touch}
                onControls={tools.ui.setPublished}
                onKeyboard={() => undefined}
                onState={onState}
                onEnded={onEnded}
                onRemoteClipboard={tools.onRemoteClipboard}
                onNotice={setNotice}
              />
            ) : (
              <StandaloneBrowserTouch
                key={phase.generation}
                id={id}
                label={label}
                machine={machine}
                viewer={phase}
                Viewer={MachineBrowserViewer}
                touch={touch}
                onState={onState}
                onEnded={onEnded}
                onNotice={setNotice}
                onHibernate={hibernate}
                onClose={leaveBrowserWorkspace}
              />
            )}
          </Suspense>
        ) : (
          <BrowserTileStatus
            message={
              row?.deleting
                ? "This browser is being deleted."
                : phase.kind === "ended"
                  ? phase.message
                  : "Starting the browser…"
            }
            onOpen={
              phase.kind === "ended" && ready
                ? (takeover) => open(takeover).catch(failed)
                : undefined
            }
          />
        )}
        {compact && tools.clipboard.prompt}
      </Box>
      {compact && tools.clipboard.dialog}
      {compact && tools.paste.dialog}
    </Box>
  );
}

export default StandaloneBrowserTile;

function BrowserTileHeader(props: {
  headerRef: React.RefObject<HTMLDivElement | null>;
  title: string;
  machine: string;
  address: string;
  setAddress: (value: string) => void;
  open: boolean;
  onGo: () => void;
  tools: ReturnType<typeof useStandaloneChrome>;
  onHibernate: (() => void) | undefined;
}): React.JSX.Element {
  const { ui, items } = props.tools;
  return (
    <Stack
      ref={props.headerRef}
      tabIndex={-1}
      direction="row"
      alignItems="center"
      sx={{ gap: 0.5, px: 1, minHeight: 40, outline: "none", containerType: "inline-size" }}
    >
      <Typography noWrap title={props.title} sx={{ fontWeight: 600, minWidth: 0 }}>
        {props.title}
      </Typography>
      <Typography noWrap color="text.secondary" title={props.machine} sx={{ minWidth: 0 }}>
        {props.machine}
      </Typography>
      <TextField
        size="small"
        value={props.address}
        placeholder="https://"
        disabled={!props.open}
        onChange={(event) => props.setAddress(event.target.value)}
        onKeyDown={(event) => {
          if (event.key === "Enter") {
            event.preventDefault();
            props.onGo();
          }
        }}
        inputProps={{ "aria-label": "Open address in the browser" }}
        sx={{ flex: "0 1 240px", minWidth: "min(120px, 25%)" }}
      />
      <DesktopBrowserActions
        chrome={ui.chrome}
        onChord={(chord) => ui.controls?.chord(chord)}
        items={[
          ...items,
          ...(props.onHibernate
            ? [{ key: "hibernate", label: "Hibernate", onSelect: props.onHibernate }]
            : []),
          { key: "close", label: "Close", onSelect: leaveBrowserWorkspace },
        ]}
      />
      <Typography
        variant="caption"
        color="text.secondary"
        sx={{ flexShrink: 0, "@container (max-width: 900px)": { display: "none" } }}
      >
        {releaseLabel()} returns to Matrix
      </Typography>
    </Stack>
  );
}

function BrowserTileStatus({
  message,
  onOpen,
}: {
  message: string;
  onOpen: ((takeover: boolean) => void) | undefined;
}): React.JSX.Element {
  return (
    <Stack
      sx={{ flex: 1, alignItems: "center", justifyContent: "center", gap: uiSize(8) }}
      role="status"
    >
      <Typography color="text.secondary">{message}</Typography>
      {onOpen && (
        <Stack direction="row" sx={{ gap: uiSize(8) }}>
          <ChromeAction
            label="Open"
            text="Open"
            icon={<OpenInBrowserOutlined />}
            onClick={() => onOpen(false)}
          />
          <ChromeAction
            label="Take over"
            text="Take over"
            icon={<SwapHorizOutlined />}
            onClick={() => onOpen(true)}
          />
        </Stack>
      )}
    </Stack>
  );
}
