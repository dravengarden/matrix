/**
 * The time to store in the one timer of the object, or null to leave it as it is.
 *
 * An earlier timer stays: it wakes the object once for nothing, and is then set again.
 * With a report each minute that costs one wake and one written row for each two to three
 * minutes, instead of one row for each report. A timer is never later than the next event.
 */
export function timerToSet(
  stored: number | null,
  events: readonly (number | null)[],
): number | null {
  const next = events.filter((at) => at !== null);
  if (next.length === 0) return null;
  const first = Math.min(...next);
  return stored !== null && stored <= first ? null : first;
}
