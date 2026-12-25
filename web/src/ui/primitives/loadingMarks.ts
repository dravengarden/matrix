// Where a placeholder stands, for the flicker signals of
// docs/ui-continuity.md. Inert until the product entry installs an observer.

/** Closed names. `reentry`: the place shows one thing until the reader
 * navigates, so a second placeholder replaces content that was on screen. */
export const LOADING_SURFACES = {
  ancestor_history: { reentry: false },
  branches: { reentry: false },
  config_bar: { reentry: false },
  conversation: { reentry: true },
  explore_page: { reentry: false },
  session_list: { reentry: true },
  session_pane: { reentry: true },
  tool_details: { reentry: false },
  viewport_restore: { reentry: false },
} as const;
export type LoadingSurfaceName = keyof typeof LOADING_SURFACES;

export interface PlaceholderObserver {
  /** `delayMs`: the placeholder is mounted hidden and revealed that much later. */
  shown(surface: LoadingSurfaceName, delayMs: number): void;
  hidden(surface: LoadingSurfaceName): void;
}

let observer: PlaceholderObserver | undefined;

export function installPlaceholderObserver(next: PlaceholderObserver): () => void {
  observer = next;
  return () => {
    if (observer === next) observer = undefined;
  };
}

/** For an effect: the placeholder is mounted until the returned cleanup, which
 * reports to the observer that saw the mount. */
export function markPlaceholder(surface: LoadingSurfaceName, delayMs = 0): () => void {
  const seenBy = observer;
  seenBy?.shown(surface, delayMs);
  return () => seenBy?.hidden(surface);
}
