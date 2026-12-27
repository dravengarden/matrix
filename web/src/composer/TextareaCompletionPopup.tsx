import { Box, Paper, Typography } from "@mui/material";
import type React from "react";

export function TextareaCompletionPopup({
  options,
  selectedOption,
  anchorTop,
  caretPlacement,
  onSelect,
}: {
  options: readonly PickerOption[];
  selectedOption: number;
  anchorTop: number;
  caretPlacement: { side: "above" | "below"; offset: number; room: number } | null;
  onSelect: (option: PickerOption) => void;
}): React.JSX.Element {
  return (
    <Paper
      elevation={6}
      sx={{
        position: "absolute",
        left: 0,
        right: 0,
        ...(caretPlacement
          ? {
              ...(caretPlacement.side === "below"
                ? { top: `${String(caretPlacement.offset + 4)}px` }
                : { bottom: `${String(caretPlacement.offset + 4)}px` }),
              maxHeight: `${String(Math.max(96, Math.min(caretPlacement.room - 8, 320)))}px`,
            }
          : { bottom: "100%", mb: 0.5 }),
        ...(!caretPlacement && {
          maxHeight:
            anchorTop > 0
              ? `clamp(120px, calc(${String(anchorTop)}px - var(--matrix-system-top-clearance, var(--cowboy-system-top-clearance)) - 12px), 40vh)`
              : "40vh",
        }),
        overflowY: "auto",
        borderRadius: 1.5,
        zIndex: 4,
        py: 0.5,
      }}
    >
      {options.map((o, index) => (
        <Box
          key={o.apply}
          role="option"
          aria-selected={index === selectedOption}
          aria-disabled={o.held}
          onMouseDown={(e): void => e.preventDefault()}
          onClick={o.held ? undefined : (): void => onSelect(o)}
          sx={{
            px: 1.5,
            py: 0.625,
            cursor: o.held ? "default" : "pointer",
            minWidth: 0,
            display: "flex",
            alignItems: "baseline",
            gap: 1,
            ...(index === selectedOption && { bgcolor: "action.selected" }),
            ...(o.held
              ? { color: "text.disabled" }
              : {
                  "&:active": { bgcolor: "action.selected" },
                  "@media (hover: hover)": { "&:hover": { bgcolor: "action.hover" } },
                }),
          }}
        >
          <Typography
            variant="body2"
            noWrap
            sx={{ fontWeight: 500, flexShrink: 0, maxWidth: o.secondary ? "60%" : "100%" }}
          >
            {o.primary}
          </Typography>
          {o.secondary != null && o.secondary !== "" && (
            <Typography
              variant="caption"
              color="text.secondary"
              noWrap
              sx={{ flex: 1, minWidth: 0 }}
            >
              {o.secondary}
            </Typography>
          )}
        </Box>
      ))}
    </Paper>
  );
}

import { useEffect, useLayoutEffect, useRef, useState } from "react";
import type { AvailableCommand } from "../protocol";
import {
  computeTrigger,
  fetchFileOptions,
  nativeTextareaCaretTop,
  type PickerOption,
  slashOptions,
  type Trigger,
} from "./textareaPickerHelpers";

export function useTextareaCompletionPicker({
  inputRef,
  value,
  expanded,
  sessionId,
  commands,
}: {
  inputRef: React.RefObject<HTMLTextAreaElement | null>;
  value: string;
  expanded: boolean;
  sessionId: string | undefined;
  commands: () => AvailableCommand[];
}) {
  const [trigger, setTrigger] = useState<Trigger | null>(null);
  const [options, setOptions] = useState<PickerOption[]>([]);
  const [selectedOption, setSelectedOption] = useState(0);
  const [anchorTop, setAnchorTop] = useState(0);
  const [caretPlacement, setCaretPlacement] = useState<{
    side: "below" | "above";
    offset: number;
    room: number;
  } | null>(null);
  const pickerOpen = Boolean(trigger) && options.length > 0;
  const commandsRef = useRef(commands);
  commandsRef.current = commands;

  useEffect(() => {
    setSelectedOption(0);
  }, [options]);

  useLayoutEffect(() => {
    if (!pickerOpen) return undefined;
    const measure = (): void => {
      const ta = inputRef.current;
      const r = ta?.getBoundingClientRect();
      if (r) setAnchorTop(r.top);
      if (!ta || !r || !expanded) {
        setCaretPlacement(null);
        return;
      }
      const caret = nativeTextareaCaretTop(ta);
      if (caret === null) {
        setCaretPlacement(null);
        return;
      }
      const lineBottom = caret.top + caret.lineHeight;
      const roomBelow = r.height - lineBottom;
      setCaretPlacement(
        roomBelow >= Math.min(200, r.height / 2)
          ? { side: "below", offset: lineBottom, room: roomBelow }
          : { side: "above", offset: r.height - caret.top, room: caret.top },
      );
    };
    measure();
    const vv = globalThis.visualViewport;
    vv?.addEventListener("resize", measure);
    vv?.addEventListener("scroll", measure);
    return () => {
      vv?.removeEventListener("resize", measure);
      vv?.removeEventListener("scroll", measure);
    };
  }, [pickerOpen, value, expanded, trigger, inputRef]);

  useEffect(() => {
    if (!trigger) {
      setOptions([]);
      return undefined;
    }
    if (trigger.type === "/") {
      setOptions(slashOptions(commandsRef.current(), trigger.query));
      return undefined;
    }
    if (!sessionId) {
      setOptions([]);
      return undefined;
    }
    let cancelled = false;
    const t = setTimeout(() => {
      void fetchFileOptions(sessionId, trigger.query).then((opts) => {
        if (!cancelled) setOptions(opts);
      });
    }, 150);
    return () => {
      cancelled = true;
      clearTimeout(t);
    };
  }, [trigger?.type, trigger?.query, sessionId]);

  const sync = (v: string, caret: number): void => setTrigger(computeTrigger(v, caret));

  return {
    trigger,
    setTrigger,
    options,
    selectedOption,
    setSelectedOption,
    anchorTop,
    caretPlacement,
    pickerOpen,
    sync,
  };
}
