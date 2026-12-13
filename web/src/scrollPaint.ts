import { frontendPerformanceIdentity, type PerformanceEngine } from "./browserIdentity";

// WebKit can retain intrinsic space without painting the returning content
// during native scrolling. Keep layout containment stable across gestures.
export const scrollEngine = frontendPerformanceIdentity(
  globalThis.navigator?.userAgent ?? "",
  globalThis.navigator?.maxTouchPoints ?? 0,
).engine;

export function offscreenScrollSx(size: string, engine: PerformanceEngine) {
  return engine === "webkit" ? {} : {
    contentVisibility: "auto",
    containIntrinsicSize: `auto ${size}`,
  };
}

export const codeChunkSx = { display: "block", ...offscreenScrollSx("1920px", scrollEngine) };
