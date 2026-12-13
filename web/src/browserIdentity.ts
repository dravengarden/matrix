export type PerformanceEngine = "blink" | "webkit" | "gecko" | "other";
export type PerformancePlatform = "ios" | "macos" | "web";

export function frontendPerformanceIdentity(userAgent: string, maxTouchPoints: number) {
  const ios = /iPad|iPhone|iPod/.test(userAgent) ||
    (/Macintosh/.test(userAgent) && maxTouchPoints > 1);
  const platform: PerformancePlatform = ios ? "ios" : /Macintosh/.test(userAgent) ? "macos" : "web";
  const engine: PerformanceEngine = !ios && /\b(?:Chrome|Chromium|HeadlessChrome)\//.test(userAgent)
    ? "blink"
    : !ios && /\bFirefox\//.test(userAgent)
      ? "gecko"
      : /\bAppleWebKit(?:\/|\b)/.test(userAgent)
        ? "webkit"
        : "other";
  return { platform, engine };
}
