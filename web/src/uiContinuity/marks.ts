// Commit and navigation marks of the continuity signals
// (docs/ui-continuity.md). Inert until the page installs an observer, so
// components can call them in tests and Storybook without any telemetry.

export type NavigationKind = "session" | "workspace";

export interface NavigationObserver {
  surfaceCommitted(): void;
  navigated(kind: NavigationKind): void;
}

let observer: NavigationObserver | undefined;
/** Shells and readers mounted now, counted with or without an observer. */
let surfaces = 0;

export function installNavigationObserver(next: NavigationObserver): () => void {
  observer = next;
  return () => {
    if (observer === next) observer = undefined;
  };
}

/** For an effect: a shell or a reader is mounted until the returned cleanup. */
export function markSurface(): () => void {
  surfaces += 1;
  observer?.surfaceCommitted();
  return () => {
    surfaces -= 1;
  };
}

export function hasMarkedSurface(): boolean {
  return surfaces > 0;
}

export function noteNavigation(kind: NavigationKind): void {
  observer?.navigated(kind);
}
