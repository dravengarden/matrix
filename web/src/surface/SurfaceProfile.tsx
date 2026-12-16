import { createContext, useContext, useLayoutEffect, useMemo } from "react";
import { useMediaQuery } from "@mui/material";
import { configureInactivePayloadBudget } from "../clientResources/payloadBudget";
import { classifySurface, type SurfaceProfile } from "./profile";

export type { SurfaceInput, SurfaceKind, SurfaceProfile } from "./profile";

/** Optional surface read for components that may render outside a provider. */
export const SurfaceContext = createContext<SurfaceProfile | null>(null);

function nativeDesktopHost(): boolean {
  const global = globalThis as typeof globalThis & {
    __TAURI_INTERNALS__?: unknown;
  };
  if (global.__TAURI_INTERNALS__ !== undefined) return true;

  const nav = global.navigator;
  if (!nav) return false;
  const platform = nav.platform ?? "";
  // iPadOS commonly reports itself as Macintosh. Multiple touch points is the
  // reliable discriminator; do not turn an iPad with a trackpad into Desktop.
  if (/Mac/i.test(platform) && nav.maxTouchPoints > 1) return false;
  return /Mac|Win|Linux/i.test(platform);
}

export function SurfaceProvider(
  { children }: { children: React.ReactNode },
): React.JSX.Element {
  const finePointer = useMediaQuery("(pointer: fine)");
  const hover = useMediaQuery("(hover: hover)");
  const tabletWidth = useMediaQuery("(min-width: 600px)");
  const coarsePointerAvailable = useMediaQuery("(any-pointer: coarse)");
  const touchCapable = (globalThis.navigator?.maxTouchPoints ?? 0) > 0 ||
    coarsePointerAvailable;
  const profile = useMemo(
    () =>
      classifySurface({
        finePointer,
        hover,
        tabletWidth,
        touchCapable,
        desktopHost: nativeDesktopHost(),
      }),
    [finePointer, hover, tabletWidth, touchCapable],
  );
  useLayoutEffect(() => {
    configureInactivePayloadBudget(profile.kind);
    const root = globalThis.document?.documentElement;
    if (!root) return;
    const previousMatrix = root.style.getPropertyValue("--matrix-desktop-size-unit");
    const previousLegacy = root.style.getPropertyValue("--cowboy-desktop-size-unit");
    const value =
      profile.kind === "desktop"
        ? "var(--matrix-ui-unit, var(--cowboy-ui-unit, 1rem))"
        : "16px";
    root.style.setProperty("--matrix-desktop-size-unit", value);
    root.style.setProperty("--cowboy-desktop-size-unit", value);
    return () => {
      if (previousMatrix) root.style.setProperty("--matrix-desktop-size-unit", previousMatrix);
      else root.style.removeProperty("--matrix-desktop-size-unit");
      if (previousLegacy) root.style.setProperty("--cowboy-desktop-size-unit", previousLegacy);
      else root.style.removeProperty("--cowboy-desktop-size-unit");
    };
  }, [profile.kind]);
  return (
    <SurfaceContext.Provider value={profile}>
      {children}
    </SurfaceContext.Provider>
  );
}

/**
 * Provides a fixed surface profile instead of measuring the device.
 * @ux-role provider
 * @ux-usage Scenes and tests pin Desktop or phone behaviour with it; the
 * product root keeps SurfaceProvider.
 * @ux-status stable
 */
export function SurfaceScope(
  { profile, children }: { profile: SurfaceProfile; children: React.ReactNode },
): React.JSX.Element {
  return <SurfaceContext.Provider value={profile}>{children}</SurfaceContext.Provider>;
}

export function useSurfaceProfile(): SurfaceProfile {
  const profile = useContext(SurfaceContext);
  if (!profile) {
    throw new Error("useSurfaceProfile must be used inside SurfaceProvider");
  }
  return profile;
}
