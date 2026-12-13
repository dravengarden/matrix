// How a pending update looks while it arrives.
//
// A fixed or overlay banner can composite the fill independently. Callers
// embedded in moving chrome keep the paint-only fallback.

import type { UpdatePhase } from "./update-policy.ts";

/** How much of the bar is filled, 0-1.
 *
 *  A stalled download keeps the ground it took — a bar that rewound would read
 *  as the update giving up — and a page no service worker controls has no
 *  progress to show at all, so it fills only once it is ready to press. */
export function updateFillShare(phase: UpdatePhase, progress: number | undefined): number {
  // A rollback notice is not a progress bar that stopped somewhere; it is a
  // statement, and a statement is whole.
  if (phase === "ready" || phase === "reloading" || phase === "rejected") return 1;
  return progress ?? 0;
}

/** The downloaded share as a whole percent. Held under 100 until the bits are
 *  really here: a bar reading 100% while the label still says it is
 *  downloading teaches the user to distrust both. */
export function updatePercentLabel(
  progress: number | undefined,
  settled: boolean,
): string | undefined {
  if (progress === undefined) return undefined;
  const percent = Math.round(Math.max(0, Math.min(1, progress)) * 100);
  return `${String(settled ? percent : Math.min(99, percent))}%`;
}

/** Keep the track and the hit target stationary. Only a streamed download
 * animates. A cached build snaps directly to its final state. */
export function updateFillSx(
  fill: string,
  track: string,
  share: number,
  animate: boolean,
  composite = false,
) {
  const percent = Math.round(Math.max(0, Math.min(1, share)) * 100);
  if (composite) {
    return {
      backgroundColor: track,
      "&::before": {
        content: '""',
        position: "absolute",
        inset: 0,
        zIndex: -1,
        pointerEvents: "none",
        backgroundColor: fill,
        transformOrigin: "left",
        transform: `scaleX(${percent / 100})`,
        transition: animate ? "transform 400ms cubic-bezier(0.32, 0.72, 0, 1)" : "none",
      },
    };
  }
  return {
    backgroundColor: track,
    backgroundImage: `linear-gradient(0deg, ${fill}, ${fill})`,
    backgroundRepeat: "no-repeat",
    backgroundSize: `${String(percent)}% 100%`,
    // The compositor settle curve, over the batch-granular jumps the worker
    // reports.
    transition: animate ? "background-size 400ms cubic-bezier(0.32, 0.72, 0, 1)" : "none",
  };
}

/** Whether the update presents as a hairline rather than as the full bar.
 *
 *  A download is not actionable until its bits are ready: the
 *  bits arrive at the speed of the network, and a bar of text that the user
 *  can only watch is a slab of screen taken for nothing. So the unrequested
 *  download is always a line at the top edge and nothing else, and the bar — the
 *  words, the version, the press — arrives with the thing it is announcing.
 *
 *  A press or retry retains its update intent without changing the line's size. */
export function updateShowsHairline(phase: UpdatePhase): boolean {
  return phase === "downloading";
}

/** The hairline's own fill, over its own fainter track. Thin and translucent:
 *  it should read as the app quietly doing something, not as chrome. */
export function updateHairlineSx(
  tint: (opacity: number) => string,
  share: number,
  animate: boolean,
  composite = false,
) {
  return updateFillSx(tint(0.55), tint(0.14), share, animate, composite);
}
