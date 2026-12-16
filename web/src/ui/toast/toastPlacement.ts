import { persisted, useStore, type KvStorage, type StorageChanges } from "@cowboy/state-store";
import type { CSSProperties } from "react";
import { STATUS_CLEARANCE } from "../primitives/KeyScope";
import { uiSize } from "../tokens/designTokens";
import { createDualKeyStorage } from "../../storageCompat";

export const TOAST_PLACEMENT_KEY = "matrix.desktop.toastPlacement.v1";
export const LEGACY_TOAST_PLACEMENT_KEY = "cowboy.desktop.toastPlacement.v1";
export const DESKTOP_TOAST_PLACEMENTS = [
  { id: "bottom-left", title: "Bottom left" },
  { id: "bottom-right", title: "Bottom right" },
  { id: "top-center", title: "Top center" },
  { id: "top-right", title: "Top right" },
] as const;
export type DesktopToastPlacement = (typeof DESKTOP_TOAST_PLACEMENTS)[number]["id"];
export const DEFAULT_DESKTOP_TOAST_PLACEMENT: DesktopToastPlacement = "bottom-left";

export function decodeDesktopToastPlacement(raw: string): DesktopToastPlacement {
  return (
    DESKTOP_TOAST_PLACEMENTS.find((option) => option.id === raw)?.id ??
    DEFAULT_DESKTOP_TOAST_PLACEMENT
  );
}

/** Device-local chrome preference, not synced account state. The state-store
 * owns same-window subscriptions, storage failures and cross-window changes. */
export function createToastPlacementStore(storage?: KvStorage | null, changes?: StorageChanges) {
  return persisted<DesktopToastPlacement>(TOAST_PLACEMENT_KEY, DEFAULT_DESKTOP_TOAST_PLACEMENT, {
    ...createDualKeyStorage(TOAST_PLACEMENT_KEY, LEGACY_TOAST_PLACEMENT_KEY, storage, changes),
    serialize: (value) => value,
    deserialize: decodeDesktopToastPlacement,
  });
}

const placementStore = createToastPlacementStore();
export const setDesktopToastPlacement = placementStore.set;
export function useDesktopToastPlacement(): DesktopToastPlacement {
  return useStore(placementStore);
}

export const TOAST_MAX_WIDTH = "min(440px, calc(100vw - 32px))";
const TOP_CLEARANCE = `max(${uiSize(32)}, env(safe-area-inset-top, 0px))`;
const BOTTOM_CLEARANCE = `max(${uiSize(28)}, ${STATUS_CLEARANCE})`;

/** Both chrome bands stay clear, even if the notices together need a scroll
 * port. The 12px padding is the actual viewport inset (and leaves room for
 * the cards' shadows); only the cards themselves receive pointer input. */
export function desktopToastStackStyle(placement: DesktopToastPlacement): CSSProperties {
  const bottom = placement.startsWith("bottom");
  const center = placement === "top-center";
  const left = placement === "bottom-left";
  return {
    position: "fixed",
    left: center ? "50%" : left ? "0px" : "auto",
    right: left || center ? "auto" : "0px",
    top: bottom ? "auto" : TOP_CLEARANCE,
    bottom: bottom ? BOTTOM_CLEARANCE : "auto",
    transform: center ? "translateX(-50%)" : "none",
    display: "flex",
    flexDirection: bottom ? "column-reverse" : "column",
    alignItems: center ? "center" : left ? "flex-start" : "flex-end",
    gap: uiSize(6),
    padding: "12px",
    boxSizing: "border-box",
    width: "max-content",
    maxWidth: "100vw",
    maxHeight: `calc(100dvh - ${TOP_CLEARANCE} - ${BOTTOM_CLEARANCE})`,
    overflowY: "auto",
    overflowX: "hidden",
    scrollbarWidth: "none",
    pointerEvents: "none",
  };
}
