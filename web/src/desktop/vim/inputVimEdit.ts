// Pure Vim editing for native text fields (inputVim.ts). A field is one
// string; a textarea adds lines. Positions are UTF-16 indices, as the DOM
// selection API uses; the Normal cursor sits on a character, so it is at most
// `length - 1` (0 for an empty field).

export interface VimText {
  readonly value: string;
  readonly cursor: number;
}

const segmenter = new Intl.Segmenter(undefined, { granularity: "grapheme" });

export function graphemeStart(value: string, pos: number): number {
  return segmenter.segment(value).containing(Math.max(0, pos))?.index ?? value.length;
}

export function previousGrapheme(value: string, pos: number): number {
  return graphemeStart(value, pos - 1);
}

export function nextGrapheme(value: string, pos: number): number {
  const part = segmenter.segment(value).containing(pos);
  return part ? part.index + part.segment.length : value.length;
}

type CharClass = 0 | 1 | 2; // space, word, punctuation

function charClass(char: string | undefined, big: boolean): CharClass {
  if (char === undefined || /\s/.test(char)) return 0;
  if (big) return 1;
  return /[\p{L}\p{N}_]/u.test(char) ? 1 : 2;
}

export function lineStart(value: string, pos: number): number {
  return pos <= 0 ? 0 : value.lastIndexOf("\n", pos - 1) + 1;
}

export function lineEnd(value: string, pos: number): number {
  const end = value.indexOf("\n", pos);
  return end < 0 ? value.length : end;
}

/** The last character a Normal cursor may sit on in this line. */
export function normalClamp(value: string, pos: number): number {
  const start = lineStart(value, Math.min(pos, value.length));
  const end = lineEnd(value, start);
  return graphemeStart(value, Math.max(start, Math.min(pos, end - 1)));
}

export function firstNonBlank(value: string, pos: number): number {
  const start = lineStart(value, pos);
  const end = lineEnd(value, start);
  const parts = segmenter.segment(value);
  let index = start;
  while (index < end && /[ \t]/.test(value[index]!)) index += parts.containing(index)!.segment.length;
  return index;
}

/** Exclusive end of the run containing pos. */
function runEnd(parts: Intl.Segments, pos: number, big: boolean): number {
  let part = parts.containing(pos);
  const cls = charClass(part?.segment, big);
  while (part && charClass(part.segment, big) === cls) {
    pos = part.index + part.segment.length;
    part = parts.containing(pos);
  }
  return pos;
}

/** `w`/`W`: start of the next word. */
export function wordForward(value: string, pos: number, big = false): number {
  const parts = segmenter.segment(value);
  const end = runEnd(parts, pos, big);
  return charClass(parts.containing(end)?.segment, big) === 0 ? runEnd(parts, end, big) : end;
}

/** `b`/`B`: start of this or the previous word. */
export function wordBackward(value: string, pos: number, big = false): number {
  const parts = segmenter.segment(value);
  let part = parts.containing(pos - 1);
  while (part && charClass(part.segment, big) === 0) part = parts.containing(part.index - 1);
  if (!part) return 0;
  const cls = charClass(part.segment, big);
  while (part && charClass(part.segment, big) === cls) {
    pos = part.index;
    part = parts.containing(pos - 1);
  }
  return pos;
}

/** `e`/`E`: end of this or the next word. */
export function wordEnd(value: string, pos: number, big = false): number {
  const parts = segmenter.segment(value);
  let index = nextGrapheme(value, pos);
  if (charClass(parts.containing(index)?.segment, big) === 0) index = runEnd(parts, index, big);
  return previousGrapheme(value, runEnd(parts, index, big));
}

/** `f`/`F`/`t`/`T` within the line; null when the character is absent. */
export function findChar(
  value: string,
  pos: number,
  kind: "f" | "F" | "t" | "T",
  char: string,
): number | null {
  const parts = segmenter.segment(value);
  const forward = kind === "f" || kind === "t";
  const till = kind === "t" || kind === "T";
  if (pos >= value.length || value[pos] === "\n") return null;
  let current = parts.containing(pos);
  while (current) {
    const part = parts.containing(forward ? current.index + current.segment.length : current.index - 1);
    if (!part || part.segment === "\n") return null;
    if (part.segment === char && (!till || current.index !== pos)) return till ? current.index : part.index;
    current = part;
  }
  return null;
}

/** `j`/`k` in a textarea: the same grapheme column of the adjacent line. */
export function verticalMove(value: string, pos: number, delta: 1 | -1): number | null {
  const start = lineStart(value, pos);
  const end = lineEnd(value, pos);
  if (delta === 1 ? end === value.length : start === 0) return null;
  let target = delta === 1 ? end + 1 : lineStart(value, start - 1);
  const limit = lineEnd(value, target);
  const parts = segmenter.segment(value);
  for (let i = start; i < pos && target < limit; i += parts.containing(i)!.segment.length) {
    target += parts.containing(target)!.segment.length;
  }
  return normalClamp(value, target);
}

export interface VimRange {
  readonly from: number;
  readonly to: number;
  /** Whole lines (`dd`, `yy`): pasting puts them on their own line. */
  readonly linewise?: boolean;
}

/** The range an operator covers for a motion (Vim's inclusive rules). */
export function operatorRange(
  value: string,
  pos: number,
  motion: string,
  target: number,
  operator: "d" | "c" | "y",
): VimRange {
  // `cw` changes to the end of the word, like `ce`.
  if (operator === "c" && (motion === "w" || motion === "W")) {
    const parts = segmenter.segment(value);
    if (charClass(parts.containing(pos)?.segment, motion === "W") !== 0) {
      return { from: pos, to: runEnd(parts, pos, motion === "W") };
    }
  }
  const inclusive = ["e", "E", "f", "t", "$"].includes(motion);
  const from = Math.min(pos, target);
  let to = Math.max(pos, target);
  if (inclusive) to = nextGrapheme(value, to);
  // `dw` on the last word of a line stops at the line end.
  if (motion === "w" || motion === "W") to = Math.min(to, lineEnd(value, pos));
  return { from, to: Math.min(to, value.length) };
}

/** The current line, for `dd`/`cc`/`yy`. */
export function lineRange(value: string, pos: number): VimRange {
  const start = lineStart(value, pos);
  const end = lineEnd(value, pos);
  return { from: start, to: end, linewise: true };
}

export function removeRange(value: string, range: VimRange): string {
  if (range.linewise && value.includes("\n")) {
    // Remove the line and one of its separators.
    const to = range.to < value.length ? range.to + 1 : range.to;
    const from = range.to >= value.length && range.from > 0
      ? range.from - 1
      : range.from;
    return value.slice(0, from) + value.slice(to);
  }
  return value.slice(0, range.from) + value.slice(range.to);
}
