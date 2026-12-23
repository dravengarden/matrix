/** Where a unit is in its source. */
export interface Range {
  from: number;
  to: number;
  linePrefix: string;
}

/** The document with some units replaced; every other byte is the original. */
export function assemble<T extends Range>(
  text: string,
  units: readonly T[],
  translation: (unit: T) => string | undefined,
): string {
  let out = "";
  let at = 0;
  for (const unit of units) {
    const translated = translation(unit);
    if (translated === undefined) continue;
    out += text.slice(at, unit.from) + translated.replace(/\n/g, `\n${unit.linePrefix}`);
    at = unit.to;
  }
  return out + text.slice(at);
}

/** The same for a part of the document, from the units that lie in it. */
export function assembleRange<T extends Range>(
  text: string,
  from: number,
  to: number,
  units: readonly T[],
  translation: (unit: T) => string | undefined,
): string {
  const inside = units
    .filter((unit) => unit.from >= from && unit.to <= to)
    .map((unit) => ({ ...unit, unit, from: unit.from - from, to: unit.to - from }));
  return assemble(text.slice(from, to), inside, ({ unit }) => translation(unit));
}
