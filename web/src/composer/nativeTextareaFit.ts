// Budget more than one em per printable ASCII character in the product UI
// font. Tabs, fallback glyphs and uncertain wraps always take the native path.
export function shortLineCapacity(ta: HTMLTextAreaElement): number {
  const style = getComputedStyle(ta);
  const contentWidth = ta.clientWidth - parseFloat(style.paddingLeft) - parseFloat(style.paddingRight);
  const advance = 1.25 * parseFloat(style.fontSize) +
    Math.max(0, parseFloat(style.letterSpacing) || 0) + Math.max(0, parseFloat(style.wordSpacing) || 0);
  return Math.floor(contentWidth / advance);
}

export function sameShortLine(previous: string, next: string, capacity: number): boolean {
  if (!(capacity > 0)) return false;
  const start = next.lastIndexOf("\n") + 1;
  if (next.length - start > capacity || previous.length - start > capacity) return false;
  return previous.lastIndexOf("\n") + 1 === start &&
    previous.slice(0, start) === next.slice(0, start) &&
    /^[ -~]+$/.test(previous.slice(start)) && /^[ -~]+$/.test(next.slice(start));
}
