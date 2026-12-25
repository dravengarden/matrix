import { QUIET_MS, type ReaderActivity } from "./activity";
import { LOADING_SURFACES, type LoadingSurfaceName } from "../ui/primitives/loadingMarks";
import type { ContinuityReport } from "./reporter";

/** A state on screen for less than this reads as a flicker (Rule 5). */
export const FLASH_MS = 100;
/** One 60 Hz frame. A shorter state cannot be shown to have been painted. */
const FRAME_MS = 16;

export interface PlaceholderPort {
  now(): number;
  visible(): boolean;
  frame(callback: () => void): number;
  cancelFrame(id: number): void;
  /** After the current commit, whose unmounts run before its mounts. */
  settled(callback: () => void): void;
}

interface Place {
  mounted: number;
  /** Unmounted in this commit; a mount in the same commit takes over. */
  closing: boolean;
  shownAt: number;
  hiddenAt: number;
  delayMs: number;
  painted: boolean;
  frame: number | undefined;
  /** Other content took the place in the commit that unmounted this. */
  left: boolean;
  /** Since when content has stood here, while that is still the same content. */
  contentSince: number | undefined;
}

export function createPlaceholderMonitor(
  port: PlaceholderPort,
  activity: Pick<ReaderActivity, "actedSince">,
  report: ContinuityReport,
) {
  const places = new Map<LoadingSurfaceName, Place>();
  const placeOf = (surface: LoadingSurfaceName): Place => {
    let place = places.get(surface);
    if (!place) {
      place = {
        mounted: 0,
        closing: false,
        shownAt: 0,
        hiddenAt: 0,
        delayMs: 0,
        painted: false,
        frame: undefined,
        left: false,
        contentSince: undefined,
      };
      places.set(surface, place);
    }
    return place;
  };

  const finish = (surface: LoadingSurfaceName, place: Place): void => {
    if (place.frame !== undefined) port.cancelFrame(place.frame);
    place.frame = undefined;
    if (place.left || !port.visible()) return;
    const revealedAt = place.shownAt + place.delayMs;
    const visibleMs = place.hiddenAt - revealedAt;
    const { contentSince } = place;
    // Never painted: a load faster than its delay, or one within a frame. What
    // stood here before still does.
    if (!place.painted || visibleMs < FRAME_MS) {
      place.contentSince ??= place.hiddenAt;
      return;
    }
    place.contentSince = place.hiddenAt;
    // The reader left, or asked for something else: not the interface's doing.
    if (activity.actedSince(place.shownAt)) return;
    if (visibleMs < FLASH_MS)
      report("placeholder_flash", { region: surface, visible_ms: Math.round(visibleMs / 10) * 10 });
    if (
      LOADING_SURFACES[surface].reentry &&
      contentSince !== undefined &&
      !activity.actedSince(place.shownAt - QUIET_MS)
    )
      report("placeholder_reentry", {
        region: surface,
        gap_ms: Math.min(3_600_000, Math.round((revealedAt - contentSince) / 100) * 100),
      });
  };

  return {
    shown(surface: LoadingSurfaceName, delayMs: number): void {
      const place = placeOf(surface);
      place.mounted += 1;
      if (place.mounted > 1) return;
      if (place.closing) {
        place.closing = false;
        return;
      }
      place.shownAt = port.now();
      place.delayMs = delayMs;
      place.painted = place.left = false;
      place.frame = port.frame(() => {
        place.frame = undefined;
        place.painted = true;
      });
    },
    hidden(surface: LoadingSurfaceName): void {
      const place = placeOf(surface);
      place.mounted -= 1;
      if (place.mounted > 0) return;
      place.closing = true;
      place.hiddenAt = port.now();
      port.settled(() => {
        if (!place.closing) return;
        place.closing = false;
        finish(surface, place);
      });
    },
    /** Other content is coming: its first placeholder is not a second one. */
    contentChanged(): void {
      for (const place of places.values()) {
        place.contentSince = undefined;
        place.left = place.closing;
      }
    },
  };
}
