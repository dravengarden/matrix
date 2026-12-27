import { heldMark, heldReason } from "../service/serviceFunctions";
import { UnavailableBtwButton } from "./UnavailableBtwButton";
import { Box, Button } from "@mui/material";
import { useId, useLayoutEffect, useRef } from "react";
import { useDesktopFocusLayer } from "../desktop/desktopLayerFocusStore";
import { desktopLeaderLabel, DESKTOP_WORKSPACE_KEYS } from "../desktop/commands/workspaceShortcuts";
import { useBtwCaps, copyAnswer } from "./useBtwSession";
import {
  CloseAction,
  Keycap,
  UI_RADIUS,
  UI_TYPE,
  uiFocusSurfaceSx,
  uiSize,
  useUiTokens,
} from "../ui";
import { askBtw, cancelBtw, openBtw } from "./btwActions";
import { BTW_TITLE, BtwBody, BtwClear, BtwInput, type BtwProps } from "./BtwContent";
import { type BtwState, minimizeBtw, useBtw } from "./btwStore";
import { btwKey } from "./btwKeys";

export function DesktopBtwButton({ id, label = BTW_TITLE }: { id: string; label?: string }) {
  const supported = useBtwCaps(id)?.supported;
  const held = heldReason("composer.sideQuestion", id);
  if (!held && supported === false) return <UnavailableBtwButton />;
  if (!held && supported !== true) return null;
  return (
    <Button
      size="small"
      color="inherit"
      sx={{ gap: 0.5, minWidth: 0, whiteSpace: "nowrap" }}
      onClick={() => openBtw(id)}
      {...heldMark(held)}
    >
      {label}
      <Keycap size="xs" keys={desktopLeaderLabel(DESKTOP_WORKSPACE_KEYS.btw)} />
    </Button>
  );
}

function restingLabel(state: BtwState) {
  if (state.activeRequest) return `${BTW_TITLE} · Thinking…`;
  if (state.failed) return `${BTW_TITLE} · No answer`;
  return state.exchanges.length ? `${BTW_TITLE} · Answered` : BTW_TITLE;
}

export function DesktopBtwPanel({ id }: { id: string }) {
  const supported = useBtwCaps(id)?.supported;
  const state = useBtw(id);
  const tokens = useUiTokens();
  // An open panel stays: closing it by itself would hide why it failed.
  if (!state || (supported !== true && !state.open)) return null;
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
        <DesktopBtwButton id={id} label={restingLabel(state)} />
      )}
    </Box>
  );
}

function Popup({ id, state }: BtwProps) {
  const layer = useId();
  const panel = useRef<HTMLDivElement>(null);
  const input = useRef<HTMLTextAreaElement>(null);
  const scroll = useRef<HTMLDivElement>(null);
  useDesktopFocusLayer({ id: layer, kind: "popup", label: BTW_TITLE }, true);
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
      aria-label={BTW_TITLE}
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
      <Box
        sx={{
          display: "flex",
          alignItems: "center",
          gap: uiSize(4),
          pl: uiSize(12),
          pr: uiSize(6),
          pt: uiSize(6),
        }}
      >
        <Box component="strong" sx={{ flex: 1, fontSize: UI_TYPE.lg }}>
          {BTW_TITLE}
        </Box>
        <BtwClear id={id} state={state} />
        <CloseAction subject="side question" onClick={() => minimizeBtw(id)} />
      </Box>
      <BtwBody id={id} state={state} scroll={scroll} />
      <Box sx={{ display: "flex", p: uiSize(8) }}>
        <BtwInput id={id} state={state} input={input} />
      </Box>
    </Box>
  );
}
