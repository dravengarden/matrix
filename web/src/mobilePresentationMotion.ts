import { subscribeAnyDetentSheetOpen } from "@cowboy/app-shell";
import {
  mobileCodeRestLayerSx,
  mobileCodeSwipeFlattenSx,
} from "./mobileCodeSurface";
import { holdStorePresentation } from "./store";
import { MOBILE_SESSION_DRAWER_WIDTH } from "./mobileDrawerMotion";

/** Standing peek paint collapse. Settled rows each own `contain: layout
 *  paint`; leaving that in place until the 2 px claim restyles N tiles on
 *  the same frames as the first translate. Overflow and frost stay live so
 *  vertical scroll and Working marks still work at rest. */
export const mobilePeekRestLayerSx = {
  "& [data-mobile-drawer-surface] [data-key]": {
    contain: "none",
  },
  // Review CodeMirror is one viewport-sized tile at rest so a peek
  // translate does not re-raster token spans. Do not hide this layer
  // during the swipe — that flashes the code pane.
  "& [data-mobile-code-layer]": mobileCodeRestLayerSx,
};

/** Strip backdrop-filter only when the moving surface *contains* the frost
 *  (product pager, detent sheet). A dedicated drawer frost follower already
 *  has its own translate3d; toggling its filter at prepare rebuilds that
 *  layer and is the intermittent first-frame hitch. */
export const mobileFrostStripSx = {
  "& [data-detent-sheet-chrome], & [data-obsidian-sheet], & [data-mobile-backdrop-chrome], & [data-mobile-composer-shell-material], & [data-mobile-focus-composer], & [data-mobile-primary-composer], & [data-mobile-pending-editor]":
    {
      backdropFilter: "none",
      WebkitBackdropFilter: "none",
    },
};

/** Shared overflow-tile kill for transcript rows and ordinary overflow
 *  layers. Do not apply this to `.cm-scroller`: changing CodeMirror
 *  overflow remasures the document and rebuilds its iOS scroll tile on
 *  the first tracking frame. Review source uses `mobileCodeRestLayerSx`. */
export const mobileOverflowTileFlattenSx = {
  WebkitOverflowScrolling: "auto !important",
  overflow: "hidden !important",
  overflowX: "hidden !important",
  contain: "paint",
  pointerEvents: "none",
} as const;

/** Flatten iOS overflow tiles into one cached layer.
 *  Nested `-webkit-overflow-scrolling: touch` each become their own
 *  compositor tile; translating a parent then relocates that whole tile
 *  tree every frame even when JS is idle. Apply this only after the
 *  swipe is claimed — overflow:hidden would break vertical scroll. */
export const mobileCompositorFlattenSx = {
  ...mobileCodeSwipeFlattenSx,
  // Only the peeking page. The Sessions/Review rail uses the same
  // overflow-layer marker so it can scroll; freezing it while the
  // drawer is open makes every session row un-tappable.
  "& [data-mobile-drawer-surface] [data-transcript-session], & [data-mobile-drawer-surface] [data-mobile-overflow-layer]":
    mobileOverflowTileFlattenSx,
  // Settled rows each own a paint layer. Flatten them into the peek so a
  // long transcript is one tile during the swipe, not N independent ones.
  "& [data-mobile-drawer-surface] [data-key]": {
    contain: "none",
  },
  "& [data-mobile-drawer-surface] .MuiCircularProgress-root, & [data-mobile-drawer-surface] .MuiSkeleton-root, & [data-mobile-drawer-surface] [data-mobile-css-animation]":
    {
      animationPlayState: "paused",
    },
};

/** Non-destructive compositor pre-warming for drawer prepare (2px tremor).
 *  Keeps overflow scrolling & pointer-events live until the swipe is claimed so
 *  a vertical thumb flick on iOS is never killed by a 2px horizontal tremor. */
const mobileDrawerPrepareSx = {
  ...mobileCodeSwipeFlattenSx,
  "& [data-mobile-drawer-surface] [data-key]": {
    contain: "none",
  },
  "& [data-mobile-drawer-surface] .MuiCircularProgress-root, & [data-mobile-drawer-surface] .MuiSkeleton-root, & [data-mobile-drawer-surface] [data-mobile-css-animation]":
    {
      animationPlayState: "paused",
    },
};

export function mobilePresentationMovingRootSx(
  attr: "data-mobile-drawer-moving" | "data-mobile-product-moving",
): Record<string, unknown> {
  if (attr === "data-mobile-drawer-moving") {
    return {
      "&[data-mobile-drawer-moving='true']": mobileDrawerPrepareSx,
      // Apply overflow:hidden + pointer-events:none only after the drawer
      // actually claims the horizontal gesture (18px slop), never at 2px prepare.
      "&[data-mobile-drawer-claimed='true']": {
        ...mobileCompositorFlattenSx,
        "& [data-mobile-overflow-layer]": mobileOverflowTileFlattenSx,
      },
    };
  }
  const flatten = attr === "data-mobile-product-moving"
    ? {
      ...mobileCompositorFlattenSx,
      ...mobileFrostStripSx,
      "& [data-mobile-review-loading] .MuiCircularProgress-root": {
        animationPlayState: "paused",
      },
    }
    : { ...mobileCompositorFlattenSx };
  return {
    ...(attr === "data-mobile-product-moving" && {
      "&[data-mobile-product-settling='true'] [data-mobile-review-loading] .MuiCircularProgress-root": {
        animationPlayState: "paused",
      },
    }),
    [`&[${attr}='true']`]: {
      ...flatten,
      // The rail also translates during the gesture (drawer parallax or
      // the whole Review page). Keep it live once settled — this block
      // is moving-only.
      "& [data-mobile-overflow-layer]": mobileOverflowTileFlattenSx,
    },
  };
}

/** Settled-open hit testing. Peek layers stay full-width in layout and
 *  only translate visually, so iOS would send rail taps to the page.
 *  The painted dim keeps its swipe translate — resizing it after settle
 *  restretches the gradient and makes the veil jump. A separate close
 *  hit layer covers only the peek. */
export const mobileDrawerRailHitSx = {
  "&[data-mobile-drawer-open='true']:not([data-mobile-drawer-moving='true']) [data-mobile-drawer-surface], &[data-mobile-drawer-open='true']:not([data-mobile-drawer-moving='true']) [data-mobile-drawer-follow]":
    {
      pointerEvents: "none",
    },
  "& [data-mobile-drawer-dim]": {
    pointerEvents: "none",
  },
  "&[data-mobile-drawer-open='true']:not([data-mobile-drawer-moving='true']) [data-mobile-drawer-close]":
    {
      pointerEvents: "auto",
    },
  "&[data-mobile-drawer-open='true']:not([data-mobile-drawer-moving='true']) [data-mobile-drawer-close='left']":
    {
      left: MOBILE_SESSION_DRAWER_WIDTH,
    },
  "&[data-mobile-drawer-open='true']:not([data-mobile-drawer-moving='true']) [data-mobile-drawer-close='right']":
    {
      right: "var(--mobile-drawer-width, min(84%, 360px))",
    },
};

/** DetentSheet already disables its own blur while `data-detent-moving` is
 *  set. The remaining hitch is the Paper elevation shadow plus the page
 *  behind the sheet (CM6 + frosted chrome) still being independent tiles.
 *  Flatten the page only while a sheet is moving. Doing it for the whole
 *  open lifetime (`overflow: hidden` + `pointer-events: none` on the
 *  transcript) freezes scrolling until restart if the open registry
 *  leaks after a portaled dismiss. */
export const mobileSheetPresentationSx = {
  "& [data-detent-sheet][data-detent-moving]": {
    boxShadow: "none !important",
    backdropFilter: "none !important",
    WebkitBackdropFilter: "none !important",
  },
  "&[data-mobile-sheet-presented='true']": {
    ...mobileFrostStripSx,
  },
  "&:has([data-detent-sheet][data-detent-moving])": {
    ...mobileCompositorFlattenSx,
    ...mobileFrostStripSx,
  },
};

/** Frost the page while a sheet is open, but freeze store subscribers only
 *  while it is moving. Holding the store for the whole open lifetime made
 *  preset switches wait out the 10s acknowledgement timeout because
 *  `waitForState` could not see the optimistic config echo. */
export function bindMobileSheetPresentationHold(
  root: HTMLElement,
): () => void {
  let release: (() => void) | undefined;
  let announced = false;
  const setTranscriptPaused = (paused: boolean): void => {
    if (paused === announced) return;
    announced = paused;
    globalThis.dispatchEvent(
      new CustomEvent(
        paused
          ? "cowboy:transcript-direct-manipulation-start"
          : "cowboy:transcript-direct-manipulation-end",
      ),
    );
  };
  const applyOpen = (open: boolean): void => {
    if (open) {
      root.setAttribute("data-mobile-sheet-presented", "true");
      applyMoving();
      return;
    }
    setTranscriptPaused(false);
    release?.();
    release = undefined;
    root.removeAttribute("data-mobile-sheet-presented");
  };
  const applyMoving = (): void => {
    const moving =
      root.querySelector("[data-detent-sheet][data-detent-moving]") !==
        null;
    setTranscriptPaused(moving);
    if (moving) {
      release ??= holdStorePresentation();
      return;
    }
    release?.();
    release = undefined;
  };
  const observer = new MutationObserver(applyMoving);
  observer.observe(root, {
    subtree: true,
    childList: true,
    attributes: true,
    attributeFilter: ["data-detent-moving"],
  });
  const unsubscribe = subscribeAnyDetentSheetOpen(applyOpen);
  applyMoving();
  return () => {
    unsubscribe();
    observer.disconnect();
    applyOpen(false);
  };
}
