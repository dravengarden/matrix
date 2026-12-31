/** The surface that a story runs on. */
import type { SurfaceKind, SurfaceProfile } from "@cowboy/web/surface/SurfaceProfile";

const touch = { input: "touch", touchCapable: true, finePointer: false, hover: false } as const;

export const SURFACES: Record<SurfaceKind, SurfaceProfile> = {
  mobile: { kind: "mobile", ...touch },
  tablet: { kind: "tablet", ...touch },
  desktop: {
    kind: "desktop",
    input: "keyboard-pointer",
    touchCapable: false,
    finePointer: true,
    hover: true,
  },
};

/**
 * The surface of the device frame around the story, or null without one. A
 * frame in the review page has the reviewer's pointer, so its address names
 * the kind of device; a captured page has the pointer of the device itself.
 */
export function framedSurface(): SurfaceKind | null {
  const kind = new URLSearchParams(location.search).get("kind");
  if (kind === "phone") return "mobile";
  if (kind === "tablet" || kind === "desktop") return kind;
  if (!matchMedia("(pointer: coarse)").matches) return null;
  return matchMedia("(min-width: 600px) and (min-height: 600px)").matches ? "tablet" : "mobile";
}
