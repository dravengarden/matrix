import { Box, Button } from "@mui/material";
import { useId, useLayoutEffect, useRef } from "react";
import { useDesktopFocusLayer } from "../desktop/desktopLayerFocusStore";
import { desktopLeaderLabel, DESKTOP_WORKSPACE_KEYS } from "../desktop/commands/workspaceShortcuts";
import { useBtwCaps, copyAnswer } from "./useBtwSession";
import { Keycap, UI_RADIUS, uiFocusSurfaceSx, useUiTokens } from "../ui";
import { askBtw, cancelBtw, openBtw } from "./btwActions";
import { BtwActions, BtwBody, BtwInput, type BtwProps } from "./BtwContent";
import { minimizeBtw, useBtw } from "./btwStore";
import { btwKey } from "./btwKeys";

export function DesktopBtwButton({ id, label = "BTW" }: { id: string; label?: string }) {
  const supported = useBtwCaps(id)?.supported;
  if (supported !== true) return null;
  return (
    <Button
      size="small"
      color="inherit"
      sx={{ gap: 0.5, minWidth: 0, whiteSpace: "nowrap" }}
      onClick={() => openBtw(id)}
    >
      {label}
      <Keycap size="xs" keys={desktopLeaderLabel(DESKTOP_WORKSPACE_KEYS.btw)} />
    </Button>
  );
}

export function DesktopBtwPanel({ id }: { id: string }) {
  const supported = useBtwCaps(id)?.supported;
  const state = useBtw(id);
  const tokens = useUiTokens();
  if (supported !== true || !state) return null;
  return (
    <Box
      data-btw-panel=""
      sx={{
        position: "absolute",
        right: 10,
        bottom: "calc(var(--matrix-dock-clearance, 48px) + 6px)",
        zIndex: 5,
        pointerEvents: "auto",
        width: state.open ? "clamp(360px, 46%, 540px)" : "auto",
        maxWidth: "calc(100% - 20px)",
        bgcolor: tokens.surface.elevated,
        color: tokens.text.primary,
        borderRadius: `${UI_RADIUS.panel}px`,
        ...uiFocusSurfaceSx(state.open, tokens.shadow.overlay),
      }}
    >
      {state.open ? (
        <Popup id={id} state={state} />
      ) : (
        <DesktopBtwButton id={id} label={state.activeRequest ? "BTW · Thinking…" : "BTW · Ready"} />
      )}
    </Box>
  );
}

function Popup({ id, state }: BtwProps) {
  const layer = useId();
  const panel = useRef<HTMLDivElement>(null);
  const input = useRef<HTMLTextAreaElement>(null);
  const scroll = useRef<HTMLDivElement>(null);
  useDesktopFocusLayer({ id: layer, kind: "popup", label: "BTW" }, true);
  useLayoutEffect(() => {
    const node = panel.current!;
    const previous = document.activeElement;
    const leave = (event: Event) => {
      if (event.target instanceof Node && !node.contains(event.target)) minimizeBtw(id);
    };
    input.current?.focus({ preventScroll: true });
    if (!node.contains(document.activeElement)) node.focus({ preventScroll: true });
    document.addEventListener("focusin", leave);
    document.addEventListener("pointerdown", leave, true);
    return () => {
      document.removeEventListener("focusin", leave);
      document.removeEventListener("pointerdown", leave, true);
      if (node.contains(document.activeElement) && previous instanceof HTMLElement)
        previous.focus({ preventScroll: true });
    };
  }, [id]);
  return (
    <Box
      ref={panel}
      role="dialog"
      aria-label="BTW"
      data-desktop-focus-layer={layer}
      data-ui-exclusive-layer=""
      data-desktop-keys="own"
      tabIndex={-1}
      sx={{
        display: "flex",
        flexDirection: "column",
        maxHeight: "min(52dvh, 480px)",
        outline: "none",
      }}
      onKeyDown={(e) => {
        const action = btwKey(e.nativeEvent, e.target === input.current);
        if (!action) return;
        e.preventDefault();
        e.stopPropagation();
        switch (action) {
          case "normal":
            panel.current?.focus();
            break;
          case "insert":
            input.current?.focus();
            break;
          case "minimize":
            minimizeBtw(id);
            break;
          case "stop":
            cancelBtw(id);
            break;
          case "send":
            askBtw(id, state.draft);
            break;
          case "copy": {
            const answer = state.exchanges.at(-1)?.answer;
            if (answer) copyAnswer(answer);
            break;
          }
          default: {
            const node = scroll.current;
            if (node) node.scrollBy(0, action * (Math.abs(action) === 1 ? 40 : node.clientHeight));
          }
        }
      }}
    >
      <Box sx={{ display: "flex", alignItems: "center", gap: 1, px: 1.5, py: 0.5 }}>
        <strong>BTW</strong>
        <Box role="status" sx={{ flex: 1, color: "text.secondary", fontSize: "0.8rem" }}>
          {state.activeRequest?.status}
        </Box>
        <Button size="small" color="inherit" onClick={() => minimizeBtw(id)}>
          Minimize
        </Button>
      </Box>
      <BtwBody id={id} state={state} scroll={scroll} />
      <BtwInput id={id} state={state} input={input} />
      <Box sx={{ display: "flex", flexWrap: "wrap", justifyContent: "end", pb: 0.5, px: 1 }}>
        <BtwActions id={id} state={state} />
      </Box>
    </Box>
  );
}
