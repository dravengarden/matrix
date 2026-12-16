import { Box, GlobalStyles } from "@mui/material";
import { createContext, type ReactNode, useContext, useMemo } from "react";
import { useUiTokens } from "./useUiTokens";
import { cssTint } from "../themes/variables";

/**
 * Leader spotlight (requirements L67): while the leader is armed, every
 * control whose slot the next keys can reach lights up as a whole — not just
 * its keycap — narrows as group keys are typed, and flashes once when its
 * slot runs. Pure presentation: the app's key handler owns the state and
 * passes it in. Targeting is automatic: any control — a button
 * (`ButtonBase`, `<button>`, `role="button"`), a tab, a menu item, a link —
 * that contains a `Keycap` is a target, so no component needs an attribute.
 * `data-ui-slot-target` remains for the rare non-button control.
 */
export interface LeaderSpotlightState {
  /** The leader (`␣`) is armed. */
  readonly armed: boolean;
  /** Keys typed after `␣` so far (`"T"` after `␣T`). */
  readonly typed: string;
  /** The full slot that just ran (`"␣TR"`), for the hit flash. */
  readonly hit: string | null;
}

const REST: LeaderSpotlightState = { armed: false, typed: "", hit: null };

const LeaderSpotlightContext = createContext<LeaderSpotlightState>(REST);

export function useLeaderSpotlight(): LeaderSpotlightState {
  return useContext(LeaderSpotlightContext);
}

/** What one keycap shows under the current spotlight. */
export interface SlotSpotlight {
  /** `null` = the spotlight has no opinion (leader not armed). */
  readonly reach: "reachable" | "unreachable" | null;
  /** Number of characters (after `␣`) already typed, drawn muted. */
  readonly typedLength: number;
  readonly hit: boolean;
}

/** A slot label without the spacing some captions use (`␣G C` is `␣GC`). */
export function compactSlot(keys: string): string {
  return keys.replace(/\s+/g, "");
}

export function slotSpotlight(keys: string, state: LeaderSpotlightState): SlotSpotlight {
  const slot = compactSlot(keys);
  const hit = state.hit !== null && compactSlot(state.hit) === slot;
  if (!state.armed) return { reach: null, typedLength: 0, hit };
  if (!slot.startsWith("␣")) return { reach: "unreachable", typedLength: 0, hit };
  const rest = slot.slice(1);
  if (!rest.toUpperCase().startsWith(compactSlot(state.typed).toUpperCase())) {
    return { reach: "unreachable", typedLength: 0, hit };
  }
  return { reach: "reachable", typedLength: compactSlot(state.typed).length, hit };
}

/** Every interactive control that can carry a keycap (L67). */
export const SPOTLIGHT_TARGETS =
  ":is(button, a[href], .MuiButtonBase-root, [role='button'], [role='tab'], [role='menuitem'], [role='menuitemradio'], [role='menuitemcheckbox'], [role='option'], [data-ui-chrome-action], [data-ui-choice-menu], [data-ui-slot-target], [data-ui-action])";
const TARGETS = SPOTLIGHT_TARGETS;
/** A disabled control is never lit, whatever its keycap says (FOCUS.md "disabled ⇒ inactive"). */
const ENABLED = ":not(:disabled):not([aria-disabled='true']):not(.Mui-disabled)";

/**
 * Provides the spotlight state and the one set of styles that turns it into
 * a whole-control highlight. Mount once around the app shell.
 *
 * - Reachable: a 1px accent hairline drawn inset (no layout shift) and a
 *   faint accent wash layered over the control's own fill.
 * - Unreachable chrome dims to 55%; content (`data-ui-content`) never dims.
 * - Hit: the control that ran flashes an accent wash for 200ms (a static
 *   wash when reduced motion is requested).
 */
export function LeaderSpotlightProvider({
  state,
  children,
}: {
  state: LeaderSpotlightState;
  children: ReactNode;
}): React.JSX.Element {
  const tokens = useUiTokens();
  const styles = useMemo(() => {
    const wash = (pct: number) => {
      const tint = cssTint(tokens.accent.main, pct / 100);
      return `linear-gradient(${tint}, ${tint})`;
    };
    return {
      "@keyframes matrix-slot-hit": {
        from: {
          backgroundImage: wash(30),
          boxShadow: `inset 0 0 0 1.5px ${tokens.accent.main}`,
        },
        to: { backgroundImage: wash(0), boxShadow: `inset 0 0 0 1px transparent` },
      },
      [`[data-ui-leader] [data-slot-target-owned]`]: {
        transition: "box-shadow 120ms ease, opacity 120ms ease, background-image 120ms ease",
      },
      // Emphasis grows as the choice narrows: right after ␣ many controls
      // are reachable, so they only take a faint wash; once a group key is
      // typed the few left also gain the accent hairline.
      [`[data-ui-leader='armed'] [data-slot-target-reach='reachable']${ENABLED}`]: {
        backgroundImage: wash(6),
      },
      [`[data-ui-leader='armed'][data-ui-leader-depth='group'] [data-slot-target-reach='reachable']${ENABLED}`]:
        {
          boxShadow: `inset 0 0 0 1px ${tokens.accent.softBorder}`,
          backgroundImage: wash(9),
        },
      [`[data-ui-leader='armed'] [data-slot-target-reach='unreachable']`]: { opacity: 0.55 },
      // A control nested in a dimmed control (a tab's close button) is
      // already dimmed by its parent; never compound to 30%.
      [`[data-ui-leader='armed'] [data-slot-target-reach='unreachable'] ${TARGETS}`]: {
        opacity: 1,
      },
      // Content never dims: same specificity as the dim rule, and later.
      [`[data-ui-leader='armed'] [data-ui-content] [data-slot-target-reach]`]: {
        opacity: 1,
      },
      [`[data-ui-leader-hit='true'] [data-slot-target-hit='true']${ENABLED}`]: {
        animation: "matrix-slot-hit 240ms ease-out",
        "@media (prefers-reduced-motion: reduce)": {
          animation: "none",
          boxShadow: `inset 0 0 0 1px ${tokens.accent.softBorder}`,
        },
      },
    };
  }, [tokens.accent.main, tokens.accent.softBorder]);
  return (
    <LeaderSpotlightContext.Provider value={state}>
      <GlobalStyles styles={styles} />
      <Box
        data-ui-leader={state.armed ? "armed" : "rest"}
        data-ui-leader-hit={state.hit !== null ? "true" : undefined}
        data-ui-leader-depth={state.typed ? "group" : "root"}
        sx={{ display: "contents" }}
      >
        {children}
      </Box>
    </LeaderSpotlightContext.Provider>
  );
}
