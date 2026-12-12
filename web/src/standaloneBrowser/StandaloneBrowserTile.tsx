/** A standalone Machine browser (chg-9c8gx3) as a Desktop workspace item:
 * one compact header naming the browser and its Machine (never an account),
 * then the shared Machine browser viewer on the browser's own stream route.
 * With focus in the remote frame every key belongs to the page; the release
 * chord returns focus to Matrix. Closing the tab only detaches: the Machine
 * hibernates the browser after its grace and keeps its profile. */
import {
  BedtimeOutlined,
  ContentCopyOutlined,
  OpenInBrowserOutlined,
  SwapHorizOutlined,
} from "@mui/icons-material";
import { Box, Stack, TextField, Typography } from "@mui/material";
import { lazy, Suspense, useCallback, useEffect, useRef, useState } from "react";
import { DESKTOP_SHORTCUTS } from "../desktop/commands/workspaceShortcuts";
import {
  type BrowserStateEvent,
  type BrowserTarget,
  browserViewport,
  standaloneBrowserEndpoint,
} from "../machineBrowser/api";
import { isBrowserRelease } from "../machineBrowser/desktopBrowserLayout";
import { releaseLabel } from "../machineBrowser/DesktopBrowserModal";
import { isMac } from "../platform";
import { ChromeAction, Notice, uiSize } from "../ui";
import {
  StandaloneBrowserError,
  hibernateBrowser,
  navigateBrowser,
  normalizeStartUrl,
  openBrowser,
} from "./api";
import { refreshBrowsersSoon, useStandaloneBrowsers } from "./store";
import { documentNotice } from "../documents/DocumentNotifications";

const MachineBrowserViewer = lazy(() => import("../machineBrowser/MachineBrowserViewer"));

type Phase =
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

export function StandaloneBrowserTile({ id }: { id: string }): React.JSX.Element {
  const browsers = useStandaloneBrowsers();
  const row =
    browsers.status === "ready"
      ? browsers.list.browsers.find((item) => item.browser_id === id)
      : undefined;
  const [phase, setPhase] = useState<Phase>({ kind: "idle" });
  const [notice, setNotice] = useState<string | null>(null);
  const [address, setAddress] = useState("");
  const [remoteClip, setRemoteClip] = useState<string | null>(null);
  const frameRef = useRef<HTMLDivElement | null>(null);
  const headerRef = useRef<HTMLDivElement | null>(null);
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
            touch: false,
            portrait: false,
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
    [id],
  );

  const ready = row !== undefined && !row.deleting;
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

  const release = releaseTo(headerRef);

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

  if (browsers.status === "ready" && !row) {
    return <Notice tone="warning">This browser no longer exists.</Notice>;
  }
  const label = row?.label ?? "Browser";
  const machine = row?.machine_id ?? "";
  return (
    <Box
      data-standalone-browser={id}
      onKeyDownCapture={release}
      sx={{ flex: 1, minHeight: 0, display: "flex", flexDirection: "column" }}
    >
      <BrowserTileHeader
        headerRef={headerRef}
        title={`Browser · ${label}`}
        machine={machine}
        address={address}
        setAddress={setAddress}
        open={phase.kind === "open"}
        onGo={() => go().catch(failed)}
        remoteClip={remoteClip}
        onHibernate={
          phase.kind === "open"
            ? () => {
                hibernateBrowser(id, phase.target).finally(refreshBrowsersSoon).catch(failed);
                setPhase({
                  kind: "ended",
                  message: "The browser was hibernated.",
                  resumable: true,
                });
              }
            : undefined
        }
      />
      {notice && <Notice tone="warning">{notice}</Notice>}
      <Box ref={frameRef} sx={{ flex: 1, minHeight: 0, display: "flex", position: "relative" }}>
        {phase.kind === "open" ? (
          <Suspense fallback={null}>
            <MachineBrowserViewer
              key={phase.generation}
              account={id}
              endpoint={standaloneBrowserEndpoint(id)}
              target={phase.target}
              takeover={phase.takeover}
              touch={false}
              onControls={() => undefined}
              onKeyboard={() => undefined}
              onState={onState}
              onEnded={onEnded}
              onRemoteClipboard={setRemoteClip}
              onNotice={setNotice}
            />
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
      </Box>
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
  remoteClip: string | null;
  onHibernate: (() => void) | undefined;
}): React.JSX.Element {
  const { remoteClip } = props;
  return (
    <Stack
      ref={props.headerRef}
      tabIndex={-1}
      direction="row"
      alignItems="center"
      sx={{ gap: uiSize(8), px: uiSize(8), minHeight: uiSize(32), outline: "none" }}
    >
      <Typography noWrap sx={{ fontWeight: 600, flexShrink: 0 }}>
        {props.title}
      </Typography>
      <Typography noWrap color="text.secondary" sx={{ flexShrink: 0 }}>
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
        sx={{ flex: 1, minWidth: uiSize(120) }}
      />
      {remoteClip !== null && (
        <ChromeAction
          label="Copy remote clipboard"
          icon={<ContentCopyOutlined />}
          onClick={() => globalThis.navigator?.clipboard?.writeText(remoteClip).catch(failed)}
        />
      )}
      {props.onHibernate && (
        <ChromeAction label="Hibernate" icon={<BedtimeOutlined />} onClick={props.onHibernate} />
      )}
      <Typography variant="caption" color="text.secondary" sx={{ flexShrink: 0 }}>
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
