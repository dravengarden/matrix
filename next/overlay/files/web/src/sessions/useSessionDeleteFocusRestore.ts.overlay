import { useEffect, useRef } from "react";
import type React from "react";
import { writingHoldsFocus } from "../composer/mobileComposerFocus";
import type { SessionTree } from "../sessionTree";

/**
 * Pick the row key that should receive focus when `removedKey` disappears from
 * the visible Sessions list: prefer the item that slides into the same visual
 * slot (first surviving item after `removedKey`), falling back to the nearest
 * surviving item before it.
 */
export function pickSessionReplacementKey(
  previousOrder: readonly string[],
  removedKey: string,
  remainingKeys: ReadonlySet<string>,
): string | null {
  const index = previousOrder.indexOf(removedKey);
  if (index < 0) return null;
  for (let i = index + 1; i < previousOrder.length; i += 1) {
    const candidate = previousOrder[i];
    if (candidate && remainingKeys.has(candidate)) return candidate;
  }
  for (let i = index - 1; i >= 0; i -= 1) {
    const candidate = previousOrder[i];
    if (candidate && remainingKeys.has(candidate)) return candidate;
  }
  return null;
}

function visibleRowKeys(list: HTMLElement): string[] {
  return [...list.querySelectorAll<HTMLElement>("[data-desktop-item]")]
    .filter((candidate) => candidate.offsetParent !== null)
    .map((candidate) => candidate.dataset.desktopItem)
    .filter((key): key is string => Boolean(key));
}

function hasOpenModal(): boolean {
  return document.querySelector('[role="dialog"], [aria-modal="true"]') !== null;
}

function focusItemByKey(list: HTMLElement, key: string): boolean {
  const target = list.querySelector<HTMLElement>(
    `[data-desktop-item="${CSS.escape(key)}"]`,
  );
  if (!target || target.offsetParent === null) return false;
  target.focus({ preventScroll: true });
  target.scrollIntoView({ block: "nearest" });
  return true;
}

/**
 * Deterministic Desktop post-delete/trash focus restoration for the Sessions
 * list. Tracks the last focused row and its visible list order; whenever that
 * row is removed (whether immediately or after confirming a delete modal),
 * moves focus to the row that occupies the same visual position instead of
 * dropping focus to document.body or jumping to the top of the list.
 */
export function useSessionDeleteFocusRestore(
  desktop: boolean,
  listRef: React.RefObject<HTMLUListElement | null>,
  tree: SessionTree,
): void {
  const trackedRef = useRef<{ key: string; order: string[] } | null>(null);

  useEffect(() => {
    const list = listRef.current;
    if (!desktop || !list) return undefined;
    const recordFocus = (event: FocusEvent): void => {
      const item =
        event.target instanceof Element
          ? event.target.closest<HTMLElement>("[data-desktop-item]")
          : null;
      const key = item?.dataset.desktopItem;
      if (!key || !list.contains(item)) return;
      trackedRef.current = { key, order: visibleRowKeys(list) };
    };
    list.addEventListener("focusin", recordFocus);
    return () => list.removeEventListener("focusin", recordFocus);
  }, [desktop, listRef]);

  useEffect(() => {
    const list = listRef.current;
    const tracked = trackedRef.current;
    if (!desktop || !list || !tracked) return undefined;

    const currentOrder = visibleRowKeys(list);
    const remaining = new Set(currentOrder);
    if (remaining.has(tracked.key)) {
      trackedRef.current = { key: tracked.key, order: currentOrder };
      return undefined;
    }

    const replacement = pickSessionReplacementKey(tracked.order, tracked.key, remaining);
    if (!replacement) {
      trackedRef.current = null;
      return undefined;
    }

    const region = list.closest<HTMLElement>("[data-desktop-region='sessions.list']");
    const shouldRestoreFocus = (): boolean => {
      if (hasOpenModal() || writingHoldsFocus()) return false;
      const active = document.activeElement;
      const focusLost = !active || active === document.body || active === document.documentElement;
      const insideSessions = Boolean(
        active && (list.contains(active) || (region && region.contains(active))),
      );
      return focusLost || insideSessions || region?.dataset.desktopFocused === "true";
    };

    const apply = (): boolean => {
      if (!shouldRestoreFocus()) return false;
      const ok = focusItemByKey(list, replacement);
      if (ok) trackedRef.current = { key: replacement, order: visibleRowKeys(list) };
      return ok;
    };

    if (!hasOpenModal()) {
      const frame = requestAnimationFrame(() => {
        apply();
      });
      return () => cancelAnimationFrame(frame);
    }

    // A confirmation dialog is still open while the row was optimistically
    // removed; restore focus to the replacement slot the instant it closes.
    let frame = 0;
    const observer = new MutationObserver(() => {
      if (hasOpenModal()) return;
      observer.disconnect();
      clearTimeout(timeout);
      frame = requestAnimationFrame(() => {
        apply();
      });
    });
    observer.observe(document.body, { childList: true, subtree: true });
    const timeout = window.setTimeout(() => {
      observer.disconnect();
    }, 5000);
    return () => {
      observer.disconnect();
      clearTimeout(timeout);
      cancelAnimationFrame(frame);
    };
  }, [desktop, listRef, tree]);
}
