import { ScrollEdges } from "@cowboy/app-shell";
import { Box, ButtonBase, ClickAwayListener, Popper, type PopperProps } from "@mui/material";
import { CheckRounded } from "@mui/icons-material";
import { useId, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";
import {
  UI_CHIP_LABEL,
  UI_FONT_FAMILY,
  UI_ICON,
  UI_RADIUS,
  UI_TYPE,
  UI_VIEWPORT_MARGIN_PX,
  UI_WEIGHT,
  uiHitSlop,
  uiSize,
} from "../tokens/designTokens";
import { FirstLineGlyph } from "../primitives/FirstLineGlyph";
import {
  UI_FOCUS_ITEM_GUTTER,
  uiFocusControlChromeSx,
  uiFocusItemEdgeSx,
  uiFocusItemSx,
  uiFocusSurfaceSx,
} from "../primitives/focusStyles";
import { DropdownCaret } from "../primitives/DropdownCaret";
import { Keycap } from "../primitives/Keycap";
import { KeyClaim } from "../primitives/KeyClaim";
import {
  focusLayerStore,
  KeyLayerGate,
  KeyScope,
  useFocusLayer,
  useKeyLayerLive,
} from "../primitives/KeyScope";
import { Divider, Surface, Text } from "../primitives/layout";
import { useUiScale } from "../primitives/useUiScale";
import { useUiTokens } from "../primitives/useUiTokens";
import { choiceMenuGrammarClaims, useChoiceMenuKeys } from "./choiceMenuKeys";
export { choiceMenuIntent, type ChoiceMenuIntent } from "./choiceMenuKeys";

const compactIconSx = {
  display: "inline-flex",
  alignItems: "center",
  flexShrink: 0,
  fontSize: UI_ICON.sm,
  lineHeight: 0,
  "& .MuiSvgIcon-root": { fontSize: "inherit" },
} as const;

export interface ChoiceMenuOption<T extends string> {
  readonly id: T;
  readonly title: string;
  readonly detail?: ReactNode;
  /** Compact glyph shown in the trigger and the option row. */
  readonly icon?: ReactNode | undefined;
  /** Optional extra context for the closed trigger only. */
  readonly triggerIcon?: ReactNode;
  /** Short label shown in the trigger next to the icon (e.g. `1+2`). */
  readonly short?: string | undefined;
  /**
   * Stable mnemonic key for unordered sets (`S` Session, `D` Draft). Ordered
   * sets omit it and get their position digit `1`–`9`.
   */
  readonly key?: string | undefined;
  /** Why the option is held in its place: shown, never chosen. */
  readonly held?: string | undefined;
  /** Extra context on the option row (e.g. a relation badge). */
  readonly trailing?: ReactNode | undefined;
}

export interface ChoiceMenuAction {
  readonly id: string;
  readonly title: string;
  /** Single in-menu key (letter); also reachable as `<trigger chord><key>`. */
  readonly key: string;
  /** Global chord that runs the action without opening the menu, if any. */
  readonly chord?: string | undefined;
  readonly icon?: ReactNode | undefined;
  readonly active?: boolean | undefined;
}

export interface ChoiceMenuProps<T extends string> {
  /** Accessible name and menu heading, e.g. `Layout`. */
  label: string;
  options: readonly ChoiceMenuOption<T>[];
  /** Summary rows align leading marks and reserve space for two lines plus metadata. */
  rowLayout?: "default" | "summary" | undefined;
  /** Current choice. Omit for a command menu (no check marks, trigger shows `triggerIcon`). */
  value?: T | undefined;
  /** Command-menu trigger glyph (e.g. `+` for Create). */
  triggerIcon?: ReactNode | undefined;
  onChange: (next: T) => void;
  /** Leader chord that opens this menu (e.g. `␣WL`). Omit if there is no opening chord. */
  chord?: string | undefined;
  /** Controlled open state so the app's leader handler can open it. */
  open: boolean;
  onOpenChange: (open: boolean) => void;
  /** Secondary commands listed under the choices (e.g. Zen fullscreen). */
  actions?: readonly ChoiceMenuAction[] | undefined;
  onAction?: ((id: string) => void) | undefined;
  /**
   * Trigger emphasis: `neutral` chrome chip (default), `accent` for a chip that
   * names where input goes, `warning` for a held/pinned state.
   */
  tone?: "neutral" | "accent" | "warning" | undefined;
  /** State glyph drawn in the trigger after the label (e.g. a lock when pinned). */
  status?: ReactNode | undefined;
  /** Which trigger edge the menu aligns to. */
  align?: "start" | "end" | undefined;
  /**
   * Both appearances are framed chrome controls. `title` uses heading
   * weight and names the section in words instead of showing a view icon.
   */
  appearance?: "chip" | "title" | undefined;
}

const MIN_STATUS_CLEARANCE_PX = 36;
const POPPER_OPTIONS = { strategy: "fixed" } as const;
interface ChoiceMenuViewport {
  readonly availablePx?: number | undefined;
  readonly bottomPadding: number;
  readonly gap: number;
}

/** Fit the larger vertical opening, then let Popper keep its preferred
 * below-anchor placement whenever the actual card fits there. Its flip and
 * overflow checks use the very same usable viewport as the height cap. */
function useChoiceMenuViewport(anchorRef: React.RefObject<HTMLButtonElement | null>) {
  const scale = useUiScale();
  const [viewport, setViewport] = useState<ChoiceMenuViewport>({
    bottomPadding: MIN_STATUS_CLEARANCE_PX + UI_VIEWPORT_MARGIN_PX,
    gap: 6 * scale,
  });
  useLayoutEffect(() => {
    const anchor = anchorRef.current;
    if (!anchor) return;
    const visual = window.visualViewport;
    const margin = UI_VIEWPORT_MARGIN_PX;
    let frame = 0;
    const measure = (): void => {
      frame = 0;
      const height = visual?.height ?? document.documentElement.clientHeight;
      const top = visual?.offsetTop ?? 0;
      const bottom = top + height;
      const status = document.querySelector<HTMLElement>("[data-desktop-status-line]");
      const statusRect = status?.getBoundingClientRect();
      const clearance = Math.max(
        MIN_STATUS_CLEARANCE_PX,
        statusRect && statusRect.height > 0 ? bottom - statusRect.top : 0,
      );
      const bottomPadding = margin + clearance;
      const rect = anchor.getBoundingClientRect();
      const gap = 6 * scale;
      const above = rect.top - top - margin - gap;
      const below = bottom - bottomPadding - rect.bottom - gap;
      const availablePx = Math.max(
        0,
        Math.floor(Math.min(Math.max(above, below), height - margin - bottomPadding)),
      );
      setViewport((previous) =>
        previous.availablePx === availablePx &&
        previous.bottomPadding === bottomPadding &&
        previous.gap === gap
          ? previous
          : { availablePx, bottomPadding, gap },
      );
    };
    const schedule = (): void => {
      if (!frame) frame = requestAnimationFrame(measure);
    };
    measure();
    const observer = new ResizeObserver(schedule);
    observer.observe(anchor);
    if (anchor.parentElement) observer.observe(anchor.parentElement);
    const status = document.querySelector<HTMLElement>("[data-desktop-status-line]");
    if (status) observer.observe(status);
    // Also measure after the status line has had a chance to mount in Zen.
    schedule();
    window.addEventListener("resize", schedule);
    window.addEventListener("scroll", schedule, true);
    visual?.addEventListener("resize", schedule);
    visual?.addEventListener("scroll", schedule);
    return () => {
      cancelAnimationFrame(frame);
      observer.disconnect();
      window.removeEventListener("resize", schedule);
      window.removeEventListener("scroll", schedule, true);
      visual?.removeEventListener("resize", schedule);
      visual?.removeEventListener("scroll", schedule);
    };
  }, [anchorRef, scale]);
  return viewport;
}

/** Desktop chrome's stable mnemonic choice control (FOCUS.md "Choice menus"). */
export function ChoiceMenu<T extends string>(props: ChoiceMenuProps<T>): React.JSX.Element {
  const { options, value, open, tone = "neutral", appearance = "chip" } = props;
  const tokens = useUiTokens();
  const anchorRef = useRef<HTMLButtonElement | null>(null);
  const current =
    value === undefined ? undefined : (options.find((option) => option.id === value) ?? options[0]);
  return (
    <>
      <ChoiceMenuTrigger {...props} {...{ anchorRef, current, tone, appearance, tokens }} />
      {open ? <ChoiceMenuPopup {...props} anchorRef={anchorRef} /> : null}
    </>
  );
}

type ChoiceMenuPopupProps<T extends string> = ChoiceMenuProps<T> & {
  anchorRef: React.RefObject<HTMLButtonElement | null>;
};

function ChoiceMenuPopup<T extends string>(props: ChoiceMenuPopupProps<T>): React.JSX.Element {
  const { anchorRef, label, options, onOpenChange, actions = [], align = "end" } = props;
  const layerId = useId();
  const [order] = useState(() => focusLayerStore.reserveOrder());
  const [cursor, setCursor] = useState(0);
  const viewport = useChoiceMenuViewport(anchorRef);
  const grammarClaims = choiceMenuGrammarClaims(options, actions);
  // Register the same shared stack as Desktop's useDesktopFocusLayer,
  // without a dependency from the workbench onto the product controller.
  useFocusLayer(
    {
      id: layerId,
      kind: "popup",
      label,
      hints: [
        {
          keys: grammarClaims.includes("j") && grammarClaims.includes("k") ? "j/k" : "↑/↓",
          label: "Move",
        },
        { keys: "↵", label: "Select" },
        { keys: "Esc", label: "Close" },
      ],
    },
    true,
  );
  useChoiceMenuKeys({ ...props, layerId, cursor, setCursor, actions });

  const modifiers = useMemo<PopperProps["modifiers"]>(() => {
    const padding = {
      top: UI_VIEWPORT_MARGIN_PX,
      bottom: viewport.bottomPadding,
      left: UI_VIEWPORT_MARGIN_PX,
      right: UI_VIEWPORT_MARGIN_PX,
    };
    return [
      { name: "offset", options: { offset: [0, viewport.gap] } },
      {
        name: "flip",
        options: { padding, fallbackPlacements: [align === "start" ? "top-start" : "top-end"] },
      },
      { name: "preventOverflow", options: { padding, altAxis: true, tether: false } },
    ];
  }, [align, viewport.bottomPadding, viewport.gap]);
  const maxHeight =
    viewport.availablePx === undefined ? "62dvh" : `min(${viewport.availablePx}px, 62dvh)`;

  return (
    <Popper
      open
      anchorEl={anchorRef.current}
      placement={align === "start" ? "bottom-start" : "bottom-end"}
      popperOptions={POPPER_OPTIONS}
      modifiers={modifiers}
      sx={{ zIndex: 60 }}
    >
      <ClickAwayListener
        // L72: a press outside closes (not the later click), and a press on
        // the trigger is left to the trigger, which toggles it shut.
        mouseEvent="onMouseDown"
        touchEvent="onTouchStart"
        onClickAway={(event) => {
          if (
            focusLayerStore.top()?.id !== layerId ||
            anchorRef.current?.contains(event.target as Node)
          )
            return;
          onOpenChange(false);
        }}
      >
        <Box
          role="menu"
          aria-label={label}
          data-desktop-focus-layer={layerId}
          data-ui-exclusive-layer=""
          data-ui-choice-menu-popup={label}
        >
          <KeyLayerGate layerId={layerId} live>
            <KeyScope focused>
              <ChoiceMenuPanel
                {...props}
                {...{ actions, cursor, setCursor, grammarClaims, order, maxHeight }}
              />
            </KeyScope>
          </KeyLayerGate>
        </Box>
      </ClickAwayListener>
    </Popper>
  );
}

function ChoiceMenuPanel<T extends string>({
  label,
  options,
  grammarClaims,
  order,
  maxHeight,
  ...rows
}: Pick<
  ChoiceMenuProps<T>,
  "label" | "rowLayout" | "options" | "value" | "onChange" | "onOpenChange" | "onAction"
> & {
  actions: readonly ChoiceMenuAction[];
  cursor: number;
  setCursor: (index: number) => void;
  grammarClaims: readonly string[];
  order: number;
  maxHeight: string;
}) {
  const tokens = useUiTokens();
  const live = useKeyLayerLive();
  // Ordered sets pick by position digit `1`–`9`; a 10th row has no key.
  const keyOf = (index: number): string =>
    options[index]?.key ?? (index < 9 ? String(index + 1) : "");
  return (
    <KeyClaim keys={["Esc", "↵", ...grammarClaims]} active={live} layer layerOrder={order}>
      <Surface
        variant="panel"
        radius="panel"
        sx={{
          width: uiSize(300),
          maxWidth: `calc(100vw - ${String(UI_VIEWPORT_MARGIN_PX * 2)}px)`,
          maxHeight,
          boxSizing: "border-box",
          display: "flex",
          flexDirection: "column",
          overflow: "hidden",
          ...uiFocusSurfaceSx(live),
        }}
      >
        <Box
          sx={{
            position: "sticky",
            top: 0,
            flexShrink: 0,
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            px: uiSize(14),
            pt: uiSize(8),
            pb: uiSize(2),
          }}
        >
          <Text role="overline" tone="muted" truncate>
            {label}
          </Text>
          {!options.some((o) => o.key) && options.length > 0 ? (
            <Keycap keys={`1–${String(Math.min(9, options.length))}`} size="xs" />
          ) : null}
        </Box>
        <Box
          sx={{
            minHeight: 0,
            overflowY: "auto",
            overflowX: "hidden",
            overscrollBehavior: "contain",
            // Keep the outer item halo inside the scrollport.
            p: UI_FOCUS_ITEM_GUTTER,
            // Keep the keyboard cursor clear of ScrollEdges' physical fade.
            scrollPaddingBlock: "16px",
          }}
        >
          <ChoiceMenuRows {...rows} options={options} keyOf={keyOf} tokens={tokens} live={live} />
          <ScrollEdges />
        </Box>
      </Surface>
    </KeyClaim>
  );
}

const summaryTitleSx = {
  display: "-webkit-box",
  WebkitBoxOrient: "vertical",
  WebkitLineClamp: 2,
  lineHeight: 1.25,
  overflow: "hidden",
  overflowWrap: "anywhere",
} as const;

function choiceMenuRowSx(
  tokens: ReturnType<typeof useUiTokens>,
  focused: boolean,
  selected = false,
  summary = false,
) {
  const bg = focused ? tokens.accent.softBg : selected ? tokens.surface.selected : "transparent";
  return {
    display: "flex",
    alignItems: "center",
    gap: uiSize(10),
    width: "100%",
    minHeight: uiSize(34),
    px: uiSize(8),
    borderRadius: `${String(UI_RADIUS.inset)}px`,
    textAlign: "left" as const,
    boxSizing: "border-box",
    border: "1px solid transparent",
    ...(summary ? uiFocusItemEdgeSx(focused) : uiFocusItemSx(false, focused)),
    bgcolor: summary ? "transparent" : bg,
    // A bare trailing icon shares the menu row's glyph step; nested badges keep their size.
    "& > .MuiSvgIcon-root": { fontSize: UI_ICON.sm },
    "&:hover": { bgcolor: !summary && (focused || selected) ? bg : tokens.surface.hover },
  };
}

function ChoiceMenuRows<T extends string>({
  options,
  rowLayout,
  actions,
  cursor,
  value,
  setCursor,
  onChange,
  onOpenChange,
  onAction,
  keyOf,
  tokens,
  live,
}: Pick<
  ChoiceMenuProps<T>,
  "rowLayout" | "options" | "value" | "onChange" | "onOpenChange" | "onAction"
> & {
  actions: readonly ChoiceMenuAction[];
  cursor: number;
  setCursor: (index: number) => void;
  keyOf: (index: number) => string;
  tokens: ReturnType<typeof useUiTokens>;
  live: boolean;
}) {
  const summary = rowLayout === "summary";
  const focusedRow = useRef<HTMLButtonElement | null>(null);
  useLayoutEffect(() => {
    if (live) focusedRow.current?.scrollIntoView({ block: "nearest", inline: "nearest" });
  }, [cursor, live]);
  return (
    <>
      {options.map((option, index) => {
        const focused = live && cursor === index;
        const selected = option.id === value;
        return (
          <ButtonBase
            key={option.id}
            ref={focused ? focusedRow : undefined}
            data-choice-menu-cursor={focused ? "" : undefined}
            role={value === undefined ? "menuitem" : "menuitemradio"}
            aria-checked={value === undefined ? undefined : selected}
            data-service-later={option.held}
            aria-disabled={option.held ? true : undefined}
            aria-description={option.held}
            onMouseEnter={() => setCursor(index)}
            onClick={() => {
              if (option.held) return;
              onChange(option.id);
              onOpenChange(false);
            }}
            title={summary ? option.title : undefined}
            sx={{
              ...choiceMenuRowSx(tokens, focused, selected, summary),
              ...(summary && { minHeight: uiSize(50), py: uiSize(3) }),
            }}
          >
            {/* Glyph and text block centre in the row together; the
                            glyph sits on the title line, not the row's top (D-07). */}
            <Box
              sx={{
                flex: 1,
                minWidth: 0,
                display: "flex",
                alignItems: "flex-start",
                gap: uiSize(10),
              }}
            >
              <FirstLineGlyph
                lineHeight={summary ? summaryTitleSx.lineHeight : undefined}
                sx={{
                  ...(summary && { width: UI_ICON.sm }),
                  color: selected && !summary ? tokens.accent.fg : tokens.text.secondary,
                  // Keep alignment to the caption's first line.
                  "& .MuiSvgIcon-root": { fontSize: UI_ICON.sm },
                }}
              >
                {option.icon}
              </FirstLineGlyph>
              <Box sx={{ flex: 1, minWidth: 0, display: "flex", flexDirection: "column" }}>
                <Text
                  role="caption"
                  weight={selected && !summary ? UI_WEIGHT.strong : UI_WEIGHT.medium}
                  sx={summary ? summaryTitleSx : undefined}
                >
                  {option.title}
                </Text>
                {option.detail ? (
                  <Text role="micro" tone="muted" truncate={summary}>
                    {option.detail}
                  </Text>
                ) : null}
              </Box>
            </Box>
            {option.trailing}
            {selected ? (
              <CheckRounded sx={{ fontSize: UI_ICON.sm, color: tokens.accent.fg }} />
            ) : null}
            {keyOf(index) ? (
              <Keycap keys={keyOf(index)} size="xs" state={focused ? "active" : "available"} />
            ) : null}
          </ButtonBase>
        );
      })}
      {actions.length > 0 ? <Divider sx={{ my: uiSize(4) }} /> : null}
      {actions.map((action, actionIndex) => {
        const index = options.length + actionIndex;
        const focused = live && cursor === index;
        return (
          <ButtonBase
            key={action.id}
            ref={focused ? focusedRow : undefined}
            data-choice-menu-cursor={focused ? "" : undefined}
            role="menuitem"
            onMouseEnter={() => setCursor(index)}
            onClick={() => {
              onAction?.(action.id);
              onOpenChange(false);
            }}
            sx={choiceMenuRowSx(tokens, focused, false, summary)}
          >
            <Box
              component="span"
              sx={{
                ...compactIconSx,
                color: action.active ? tokens.accent.fg : tokens.text.secondary,
              }}
            >
              {action.icon}
            </Box>
            <Box sx={{ flex: 1, minWidth: 0 }}>
              <Text role="caption" weight={UI_WEIGHT.medium}>
                {action.title}
              </Text>
            </Box>
            {action.chord ? <Keycap keys={action.chord} size="xs" state="inactive" /> : null}
            <Keycap
              keys={action.key.toUpperCase()}
              size="xs"
              state={focused ? "active" : "available"}
            />
          </ButtonBase>
        );
      })}
    </>
  );
}

function ChoiceMenuTrigger<T extends string>({
  anchorRef,
  label,
  tone,
  current,
  chord,
  open,
  onOpenChange,
  appearance,
  tokens,
  triggerIcon,
  status,
}: Pick<
  ChoiceMenuProps<T>,
  "label" | "chord" | "open" | "onOpenChange" | "triggerIcon" | "status"
> & {
  anchorRef: React.RefObject<HTMLButtonElement | null>;
  tone: NonNullable<ChoiceMenuProps<T>["tone"]>;
  appearance: NonNullable<ChoiceMenuProps<T>["appearance"]>;
  current: ChoiceMenuOption<T> | undefined;
  tokens: ReturnType<typeof useUiTokens>;
}) {
  const triggerBg =
    tone === "warning"
      ? tokens.tones.warning.bg
      : tone === "accent" || open
        ? tokens.accent.softBg
        : tokens.surface.panel;
  const triggerBorder =
    tone === "warning"
      ? tokens.tones.warning.border
      : tone === "accent" || open
        ? tokens.accent.softBorder
        : tokens.border.subtle;
  const triggerFg =
    tone === "warning"
      ? tokens.tones.warning.fg
      : tone === "accent"
        ? tokens.accent.fg
        : tokens.text.secondary;
  const icon = current
    ? appearance === "title"
      ? undefined
      : (current.triggerIcon ?? current.icon)
    : triggerIcon;

  return (
    <ButtonBase
      ref={anchorRef}
      data-ui-choice-menu={label}
      // ChromeGroup flattens only a resting neutral chip; open or toned
      // triggers keep their fill (R3-17).
      data-ui-choice-tone={tone}
      aria-label={`${current ? `${label}: ${current.title}` : label}${chord ? ` (${chord})` : ""}`}
      // A title with no opener chord still activates with native Enter
      // when focused; do not let a neighbouring list claim that press.
      aria-keyshortcuts={chord ? undefined : "Enter"}
      data-desktop-claims={chord ? undefined : "Enter"}
      aria-haspopup="menu"
      aria-expanded={open}
      onClick={() => onOpenChange(!open)}
      data-ui-choice-appearance={appearance}
      sx={{
        height: uiSize(24),
        // L36: hit as a 28px target without growing the 24px chip.
        ...uiHitSlop(24),
        fontFamily: UI_FONT_FAMILY.ui,
        pl: uiSize(6),
        pr: uiSize(3),
        gap: uiSize(5),
        borderRadius: `${String(UI_RADIUS.control)}px`,
        maxWidth: "100%",
        border: `1px solid ${triggerBorder}`,
        bgcolor: triggerBg,
        color: triggerFg,
        "&:hover": {
          borderColor: tone === "neutral" ? tokens.border.strong : triggerBorder,
        },
        ...uiFocusControlChromeSx(false, triggerBg),
      }}
    >
      {/* A title names its view in words; the view icons stay in the menu. */}
      {icon ? (
        <Box component="span" sx={compactIconSx}>
          {icon}
        </Box>
      ) : null}
      {current?.short ? (
        <Box
          component="span"
          sx={{
            fontFamily:
              tone === "neutral" && /^[0-9×x+]+$/.test(current.short)
                ? UI_FONT_FAMILY.mono
                : UI_FONT_FAMILY.ui,
            // A chip label is exactly ChromeAction's label, in every tone.
            fontSize: appearance === "title" ? UI_TYPE.base : UI_CHIP_LABEL.fontSize,
            fontWeight: appearance === "title" ? UI_WEIGHT.heading : UI_CHIP_LABEL.fontWeight,
            color: tone === "neutral" ? tokens.text.primary : "inherit",
            overflow: "hidden",
            textOverflow: "ellipsis",
            whiteSpace: "nowrap",
          }}
        >
          {current.short}
        </Box>
      ) : null}
      {status ? (
        <Box component="span" sx={compactIconSx}>
          {status}
        </Box>
      ) : null}
      {/* L68: every trigger that drops a list down in place carries the caret
            (choice menus, command menus, the view title alike); › is for
            controls that open a modal. The caret sits before the keycap. */}
      <DropdownCaret open={open} />
      {chord ? <Keycap keys={chord} size="xs" state={open ? "active" : "available"} /> : null}
    </ButtonBase>
  );
}
