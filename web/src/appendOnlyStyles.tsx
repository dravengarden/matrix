import { __unsafe_useEmotionCache } from "@emotion/react";
import type { PerformanceEngine } from "./browserIdentity";
import { scrollEngine } from "./scrollPaint";

/** Whether Emotion keeps inserting rules into one large sheet. */
export function sharesOneSheet(engine: PerformanceEngine): boolean {
  return engine !== "webkit";
}

/** On WebKit, makes Emotion add each new rule in a `<style>` element of its own.
 *
 * Emotion's production default inserts every rule into one large sheet. WebKit
 * answers any `insertRule` there by recalculating the style of the whole
 * document, so the first use of any look (a menu, a state, a width) stalled the
 * page. An appended sheet only restyles the elements its rules can match. Rules,
 * their order and the class names stay the same. Blink is fast either way and
 * keeps the default, which costs it slightly less.
 *
 * Render it above everything that uses the cache.
 */
export function AppendOnlyStyles({
  engine = scrollEngine,
}: {
  engine?: PerformanceEngine;
}): null {
  // There is no shared cache outside a browser.
  const cache = __unsafe_useEmotionCache() as ReturnType<typeof __unsafe_useEmotionCache> | null;
  if (cache && !sharesOneSheet(engine)) cache.sheet.isSpeedy = false;
  return null;
}
