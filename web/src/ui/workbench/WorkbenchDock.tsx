import { Box, ButtonBase, type SxProps, type Theme } from "@mui/material";
import type { ReactNode } from "react";
import {
  UI_FONT_FAMILY,
  UI_ICON,
  UI_MOTION,
  UI_RADIUS,
  UI_TOUCH_TARGET,
  type MatrixUiTokens,
  type UiTone,
  uiSize,
  UI_TYPE,
  UI_WEIGHT,
} from "../tokens/designTokens";
import { LoadingMark, StatusDot } from "../primitives/StatusBadge";
import { OpensChevron } from "../primitives/OpensChevron";
import { useUiTokens } from "../primitives/useUiTokens";

const dockGlyphSx = {
  display: "inline-flex",
  fontSize: UI_ICON.md,
  lineHeight: 1,
  "& .MuiSvgIcon-root": { fontSize: "inherit" },
} as const;

export interface WorkbenchSlot {
  readonly id: string;
  readonly label: string;
  readonly icon: ReactNode;
  readonly lane?: "pinned" | "live" | "open" | undefined;
  readonly statusTone?: UiTone | undefined;
  readonly running?: boolean | undefined;
  readonly dirty?: boolean | undefined;
}

export interface MobileWorkbenchDockProps {
  slots: readonly WorkbenchSlot[];
  activeSlotId: string;
  onSelectSlot: (id: string) => void;
  overflowCount?: number | undefined;
  onOpenDeck?: (() => void) | undefined;
  onAddSlot?: (() => void) | undefined;
  onBackToAgent: () => void;
  agentIcon: ReactNode;
  agentRunning?: boolean | undefined;
  identTitle: string;
  identBinding: string;
  externalContext?: boolean | undefined;
  armedWrite?: boolean | undefined;
  onOpenNavigator?: (() => void) | undefined;
  triggerLabel: string;
  triggerIcon: ReactNode;
  triggerTone?: "accent" | "success" | "warning" | "error" | undefined;
  onTrigger: () => void;
  /** Compact single-row bar for short phone-landscape viewports. */
  compact?: boolean | undefined;
  /** Hide the Back-to-Agent button when docked side-by-side on iPad Landscape. */
  docked?: boolean | undefined;
  sx?: SxProps<Theme> | undefined;
}

function SlotRailTile({
  slot,
  active,
  tokens,
  onSelect,
}: {
  slot: WorkbenchSlot;
  active: boolean;
  tokens: MatrixUiTokens;
  onSelect: (id: string) => void;
}): React.JSX.Element {
  const isLive = slot.lane === "live";
  return (
    <ButtonBase
      role="tab"
      aria-selected={active}
      onClick={() => onSelect(slot.id)}
      sx={{
        position: "relative",
        flex: "1 1 0",
        minWidth: uiSize(UI_TOUCH_TARGET.primary),
        height: uiSize(UI_TOUCH_TARGET.primary),
        borderRadius: `${String(UI_RADIUS.control)}px`,
        display: "flex",
        flexDirection: "column",
        alignItems: "center",
        justifyContent: "center",
        gap: uiSize(3),
        px: uiSize(4),
        bgcolor: active ? tokens.accent.softBg : tokens.surface.panel,
        border: isLive
          ? `1px dashed ${active ? tokens.accent.main : tokens.border.strong}`
          : `1px solid ${active ? tokens.accent.softBorder : tokens.border.subtle}`,
        boxShadow: active ? `inset 0 0 0 1px ${tokens.accent.focusHalo}` : "none",
        color: active ? tokens.accent.fg : tokens.text.secondary,
        transition: `background-color ${UI_MOTION.instant}, border-color ${UI_MOTION.instant}`,
      }}
    >
      {slot.lane === "pinned" ? (
        <Box
          aria-hidden="true"
          sx={{
            position: "absolute",
            top: uiSize(6),
            left: uiSize(6),
            width: uiSize(4),
            height: uiSize(4),
            borderRadius: "50%",
            bgcolor: tokens.text.muted,
          }}
        />
      ) : null}
      {slot.statusTone ? (
        <Box
          aria-hidden="true"
          sx={{
            position: "absolute",
            top: uiSize(6),
            right: uiSize(6),
            display: "inline-flex",
          }}
        >
          <StatusDot tone={slot.statusTone} size={5} />
        </Box>
      ) : null}
      <Box component="span" sx={dockGlyphSx}>
        {slot.running ? <LoadingMark tone="accent" size={14} /> : slot.icon}
      </Box>
      <Box
        component="span"
        sx={{
          fontFamily: UI_FONT_FAMILY.mono,
          fontSize: UI_TYPE.xs,
          fontWeight: active ? UI_WEIGHT.heading : UI_WEIGHT.strong,
          fontStyle: isLive ? "italic" : "normal",
          lineHeight: 1,
          maxWidth: "100%",
          overflow: "hidden",
          textOverflow: "ellipsis",
          whiteSpace: "nowrap",
        }}
      >
        {slot.dirty ? `${slot.label}•` : slot.label}
      </Box>
    </ButtonBase>
  );
}

function TacticalRow({
  tokens,
  onBackToAgent,
  agentIcon,
  agentRunning,
  identTitle,
  identBinding,
  externalContext,
  armedWrite,
  onOpenNavigator,
  triggerLabel,
  triggerIcon,
  triggerTone,
  onTrigger,
  docked = false,
}: {
  tokens: MatrixUiTokens;
  onBackToAgent: () => void;
  agentIcon: ReactNode;
  agentRunning: boolean;
  identTitle: string;
  identBinding: string;
  externalContext: boolean;
  armedWrite: boolean;
  onOpenNavigator: (() => void) | undefined;
  triggerLabel: string;
  triggerIcon: ReactNode;
  triggerTone: "accent" | "success" | "warning" | "error";
  onTrigger: () => void;
  docked?: boolean | undefined;
}): React.JSX.Element {
  const triggerPalette = triggerTone === "accent" ? tokens.tones.accent : tokens.tones[triggerTone];
  return (
    <Box
      sx={{
        display: "flex",
        alignItems: "center",
        gap: uiSize(6),
        minHeight: uiSize(UI_TOUCH_TARGET.primary),
      }}
    >
      {!docked ? <ReturnToAgent {...{ tokens, onBackToAgent, agentIcon, agentRunning }} /> : null}

      <ButtonBase
        aria-label={`Open navigator for ${identTitle}`}
        onClick={onOpenNavigator}
        sx={{
          flex: 1,
          minWidth: 0,
          height: uiSize(UI_TOUCH_TARGET.primary),
          px: uiSize(10),
          borderRadius: `${String(UI_RADIUS.control)}px`,
          bgcolor: tokens.surface.panel,
          border: `1px solid ${armedWrite ? tokens.tones.error.border : tokens.border.subtle}`,
          display: "flex",
          flexDirection: "column",
          alignItems: "flex-start",
          justifyContent: "center",
          gap: "2px",
          textAlign: "left",
        }}
      >
        <Box
          sx={{ display: "flex", alignItems: "center", gap: uiSize(4), width: "100%", minWidth: 0 }}
        >
          <Box
            component="span"
            sx={{
              fontSize: UI_TYPE.md,
              fontWeight: UI_WEIGHT.strong,
              color: tokens.text.primary,
              overflow: "hidden",
              textOverflow: "ellipsis",
              whiteSpace: "nowrap",
            }}
          >
            {identTitle}
          </Box>
          <Box
            component="span"
            sx={{ fontSize: UI_TYPE.sm, color: tokens.text.muted, flexShrink: 0 }}
          >
            ▴
          </Box>
        </Box>
        <Box
          component="span"
          sx={{
            fontFamily: UI_FONT_FAMILY.mono,
            fontSize: UI_TYPE.xs,
            color: armedWrite
              ? tokens.tones.error.fg
              : externalContext
                ? tokens.tones.warning.fg
                : tokens.text.muted,
            overflow: "hidden",
            textOverflow: "ellipsis",
            whiteSpace: "nowrap",
            width: "100%",
          }}
        >
          {`${externalContext ? "≠ " : ""}${identBinding}`}
        </Box>
      </ButtonBase>

      <ButtonBase
        aria-label={triggerLabel}
        onClick={onTrigger}
        sx={{
          minWidth: uiSize(66),
          height: uiSize(UI_TOUCH_TARGET.primary),
          px: uiSize(10),
          flexShrink: 0,
          borderRadius: `${String(UI_RADIUS.control)}px`,
          bgcolor: triggerPalette.solid,
          color: triggerPalette.solidText,
          display: "flex",
          flexDirection: "column",
          alignItems: "center",
          justifyContent: "center",
          gap: "2px",
          boxShadow: tokens.shadow.control,
          fontSize: UI_TYPE.xs,
          fontWeight: UI_WEIGHT.heading,
        }}
      >
        <Box component="span" sx={dockGlyphSx}>
          {triggerIcon}
        </Box>
        <span>{triggerLabel}</span>
      </ButtonBase>
    </Box>
  );
}

function SlotRailStrip({
  slots,
  activeSlotId,
  onSelectSlot,
  overflowCount,
  onOpenDeck,
  onAddSlot,
  compact,
  docked,
  onBackToAgent,
  agentIcon,
  agentRunning,
  triggerLabel,
  triggerIcon,
  triggerTone,
  onTrigger,
  tokens,
}: {
  slots: readonly WorkbenchSlot[];
  activeSlotId: string;
  onSelectSlot: (id: string) => void;
  overflowCount: number;
  onOpenDeck: (() => void) | undefined;
  onAddSlot: (() => void) | undefined;
  compact: boolean;
  docked: boolean;
  onBackToAgent: () => void;
  agentIcon: ReactNode;
  agentRunning: boolean;
  triggerLabel: string;
  triggerIcon: ReactNode;
  triggerTone: "accent" | "success" | "warning" | "error";
  onTrigger: () => void;
  tokens: MatrixUiTokens;
}): React.JSX.Element {
  const triggerPalette = triggerTone === "accent" ? tokens.tones.accent : tokens.tones[triggerTone];
  const btnHeight = `${String(compact ? UI_TOUCH_TARGET.frequent : UI_TOUCH_TARGET.primary)}px`;
  return (
    <Box
      role="tablist"
      aria-label="Workbench tabs"
      sx={{ display: "flex", alignItems: "center", gap: uiSize(4), minHeight: btnHeight }}
    >
      {compact && !docked ? (
        <ButtonBase
          aria-label="Return to Agent"
          onClick={onBackToAgent}
          sx={{
            position: "relative",
            width: btnHeight,
            height: btnHeight,
            flexShrink: 0,
            borderRadius: `${String(UI_RADIUS.control)}px`,
            bgcolor: tokens.surface.panel,
            border: `1px solid ${tokens.border.strong}`,
            color: tokens.text.primary,
          }}
        >
          <Box component="span" sx={{ ...dockGlyphSx, fontSize: UI_ICON.lg }}>
            {agentIcon}
          </Box>
          <Box sx={{ position: "absolute", top: uiSize(4), right: uiSize(4) }}>
            <StatusDot tone={agentRunning ? "accent" : "success"} pulse={agentRunning} size={5} />
          </Box>
        </ButtonBase>
      ) : null}
      {slots.map((slot) => (
        <SlotRailTile
          key={slot.id}
          slot={slot}
          active={slot.id === activeSlotId}
          tokens={tokens}
          onSelect={onSelectSlot}
        />
      ))}
      {onOpenDeck ? (
        <ButtonBase
          aria-label="Open tab deck"
          onClick={onOpenDeck}
          sx={{
            width: btnHeight,
            height: btnHeight,
            flexShrink: 0,
            borderRadius: `${String(UI_RADIUS.control)}px`,
            bgcolor: tokens.surface.subtle,
            border: `1px solid ${tokens.border.subtle}`,
            color: tokens.text.secondary,
            fontFamily: UI_FONT_FAMILY.mono,
            fontSize: UI_TYPE.xs,
            fontWeight: UI_WEIGHT.heading,
          }}
        >
          {overflowCount > 0 ? `+${String(overflowCount)}` : "Deck"}
        </ButtonBase>
      ) : null}
      {onAddSlot ? (
        <ButtonBase
          aria-label="Open new workbench tab"
          onClick={onAddSlot}
          sx={{
            width: uiSize(UI_TOUCH_TARGET.frequent),
            height: btnHeight,
            flexShrink: 0,
            borderRadius: `${String(UI_RADIUS.control)}px`,
            bgcolor: tokens.surface.subtle,
            border: `1px solid ${tokens.border.subtle}`,
            color: tokens.text.primary,
            fontSize: UI_TYPE["2xl"],
            fontWeight: UI_WEIGHT.strong,
          }}
        >
          +
        </ButtonBase>
      ) : null}
      {compact ? (
        <ButtonBase
          aria-label={triggerLabel}
          onClick={onTrigger}
          sx={{
            minWidth: uiSize(68),
            height: btnHeight,
            px: uiSize(10),
            flexShrink: 0,
            borderRadius: `${String(UI_RADIUS.control)}px`,
            bgcolor: triggerPalette.solid,
            color: triggerPalette.solidText,
            display: "inline-flex",
            alignItems: "center",
            justifyContent: "center",
            gap: uiSize(4),
            boxShadow: tokens.shadow.control,
            fontSize: UI_TYPE.sm,
            fontWeight: UI_WEIGHT.heading,
          }}
        >
          <Box component="span" sx={dockGlyphSx}>
            {triggerIcon}
          </Box>
          <span>{triggerLabel}</span>
        </ButtonBase>
      ) : null}
    </Box>
  );
}

/**
 * 96px Mobile Right-Workbench Flight Dock (`Row 1` non-scrolling Slot Rail +
 * `Row 2` Tactical Row with bottom-right HOTAS Trigger).
 */
export function MobileWorkbenchDock({
  slots,
  activeSlotId,
  onSelectSlot,
  overflowCount = 0,
  onOpenDeck,
  onAddSlot,
  onBackToAgent,
  agentIcon,
  agentRunning = false,
  identTitle,
  identBinding,
  externalContext = false,
  armedWrite = false,
  onOpenNavigator,
  triggerLabel,
  triggerIcon,
  triggerTone = "accent",
  onTrigger,
  compact = false,
  docked = false,
  sx,
}: MobileWorkbenchDockProps): React.JSX.Element {
  const tokens = useUiTokens();

  return (
    <Box
      data-ui-workbench-dock={compact ? "mobile-compact" : docked ? "tablet-docked" : "mobile"}
      data-mobile-pager-ignore="true"
      sx={[
        {
          position: "relative",
          display: "flex",
          flexDirection: "column",
          gap: uiSize(4),
          pl: docked ? uiSize(8) : "max(8px, var(--apple-safe-area-left, 0px))",
          pr: docked ? uiSize(8) : "max(8px, var(--apple-safe-area-right, 0px))",
          pt: uiSize(6),
          pb: "calc(var(--apple-safe-area-bottom, 10px) + 6px)",
          bgcolor: tokens.surface.canvas,
          // Armed write turns the whole hairline error-toned; no 2px edge
          // stripe (D-04: state is never an accent edge).
          borderTop: `1px solid ${armedWrite ? tokens.tones.error.solid : tokens.border.strong}`,
          boxShadow: `0 -10px 24px ${tokens.surface.canvas}`,
          flexShrink: 0,
        },
        ...(Array.isArray(sx) ? sx : sx ? [sx] : []),
      ]}
    >
      <SlotRailStrip
        slots={slots}
        activeSlotId={activeSlotId}
        onSelectSlot={onSelectSlot}
        overflowCount={overflowCount}
        onOpenDeck={onOpenDeck}
        onAddSlot={onAddSlot}
        compact={compact}
        docked={docked}
        onBackToAgent={onBackToAgent}
        agentIcon={agentIcon}
        agentRunning={agentRunning}
        triggerLabel={triggerLabel}
        triggerIcon={triggerIcon}
        triggerTone={triggerTone}
        onTrigger={onTrigger}
        tokens={tokens}
      />

      {!compact ? (
        <TacticalRow
          tokens={tokens}
          onBackToAgent={onBackToAgent}
          agentIcon={agentIcon}
          agentRunning={agentRunning}
          identTitle={identTitle}
          identBinding={identBinding}
          externalContext={externalContext}
          armedWrite={armedWrite}
          onOpenNavigator={onOpenNavigator}
          triggerLabel={triggerLabel}
          triggerIcon={triggerIcon}
          triggerTone={triggerTone}
          onTrigger={onTrigger}
          docked={docked}
        />
      ) : null}
    </Box>
  );
}

export interface AgentCapsule {
  readonly id: string;
  readonly label: string;
  readonly kind: "in_place" | "workbench";
  readonly tone?: UiTone | undefined;
  readonly running?: boolean | undefined;
  readonly active?: boolean | undefined;
}

export interface MobileAgentCapsuleRailProps {
  capsules: readonly AgentCapsule[];
  onPress: (id: string) => void;
  sx?: SxProps<Theme> | undefined;
}

/**
 * Single non-scrolling Mobile Agent telemetry rail replacing stacked bars
 * above the composer. `▴` = in-place card; `›` pinned right = Right Workbench.
 */
export function MobileAgentCapsuleRail({
  capsules,
  onPress,
  sx,
}: MobileAgentCapsuleRailProps): React.JSX.Element {
  const tokens = useUiTokens();
  const inPlace = capsules.filter((c) => c.kind === "in_place");
  const workbench = capsules.filter((c) => c.kind === "workbench");

  const renderCapsule = (item: AgentCapsule): React.JSX.Element => {
    const tone = item.tone ?? "neutral";
    const palette = item.active ? tokens.tones.accent : tokens.tones[tone];
    return (
      <ButtonBase
        key={item.id}
        aria-pressed={item.active}
        onClick={() => onPress(item.id)}
        sx={{
          display: "inline-flex",
          alignItems: "center",
          gap: uiSize(5),
          height: uiSize(32),
          px: uiSize(9),
          borderRadius: `${String(UI_RADIUS.inset)}px`,
          bgcolor: item.active ? tokens.accent.softBg : tokens.surface.panel,
          border: `1px solid ${item.active ? tokens.accent.softBorder : tone !== "neutral" ? palette.border : tokens.border.subtle}`,
          color: item.active
            ? tokens.accent.fg
            : tone !== "neutral"
              ? palette.fg
              : tokens.text.secondary,
          fontSize: UI_TYPE.sm,
          fontWeight: UI_WEIGHT.strong,
          fontVariantNumeric: "tabular-nums",
          whiteSpace: "nowrap",
          minWidth: 0,
        }}
      >
        {item.running ? <LoadingMark tone={tone} size={11} /> : null}
        <span>{item.label}</span>
        {item.kind === "workbench" ? (
          <OpensChevron />
        ) : (
          <Box component="span" sx={{ fontSize: UI_TYPE.sm, opacity: 0.72 }}>
            ▴
          </Box>
        )}
      </ButtonBase>
    );
  };

  return (
    <Box
      data-ui-agent-capsule-rail=""
      sx={[
        {
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          gap: uiSize(6),
          minHeight: uiSize(36),
          px: uiSize(10),
          py: "2px",
        },
        ...(Array.isArray(sx) ? sx : sx ? [sx] : []),
      ]}
    >
      <Box
        sx={{
          display: "flex",
          alignItems: "center",
          gap: uiSize(5),
          minWidth: 0,
          overflow: "hidden",
        }}
      >
        {inPlace.map(renderCapsule)}
      </Box>
      <Box sx={{ display: "flex", alignItems: "center", gap: uiSize(5), flexShrink: 0 }}>
        {workbench.map(renderCapsule)}
      </Box>
    </Box>
  );
}

function ReturnToAgent({
  tokens,
  onBackToAgent,
  agentIcon,
  agentRunning,
}: {
  tokens: MatrixUiTokens;
  onBackToAgent: () => void;
  agentIcon: ReactNode;
  agentRunning: boolean;
}) {
  return (
    <ButtonBase
      aria-label="Return to Agent"
      onClick={onBackToAgent}
      sx={{
        position: "relative",
        width: uiSize(UI_TOUCH_TARGET.primary),
        height: uiSize(UI_TOUCH_TARGET.primary),
        flexShrink: 0,
        borderRadius: `${String(UI_RADIUS.control)}px`,
        bgcolor: tokens.surface.panel,
        border: `1px solid ${tokens.border.strong}`,
        color: tokens.text.primary,
        display: "inline-flex",
        alignItems: "center",
        justifyContent: "center",
      }}
    >
      <Box component="span" sx={{ ...dockGlyphSx, fontSize: UI_ICON.lg }}>
        {agentIcon}
      </Box>
      <Box sx={{ position: "absolute", top: uiSize(5), right: uiSize(5) }}>
        <StatusDot tone={agentRunning ? "accent" : "success"} pulse={agentRunning} size={6} />
      </Box>
    </ButtonBase>
  );
}
