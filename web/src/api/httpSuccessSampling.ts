import type { UiTelemetryFields } from "../uiTelemetry";

/** One ordinary success per route class and this window proves the traffic. */
export const SUCCESS_WINDOW_MS = 5 * 60_000;
/** A success at least this slow is always evidence of its own. */
export const SLOW_SUCCESS_MS = 1_000;

/**
 * Successes were 72 % of all retained UI records: they spent the shared rate
 * budget and pushed failures out of the bounded log within three days. Keep
 * every slow or retried success, and one ordinary success per window that also
 * says how many came before it.
 *
 * Returns the fields to record, or null when the success is only counted.
 */
export function createSuccessSampler(now: () => number = () => performance.now()) {
  const windows = new Map<unknown, { reportedAt: number; coalesced: number }>();
  return (fields: UiTelemetryFields): UiTelemetryFields | null => {
    const at = now();
    const window = windows.get(fields.route_class);
    const notable = Number(fields.duration_ms) >= SLOW_SUCCESS_MS || Number(fields.attempt) > 1;
    if (window && !notable && at - window.reportedAt < SUCCESS_WINDOW_MS) {
      window.coalesced += 1;
      return null;
    }
    const coalesced = window?.coalesced ?? 0;
    // A notable success carries the count but leaves the window as it is.
    windows.set(fields.route_class, {
      reportedAt: window && notable ? window.reportedAt : at,
      coalesced: 0,
    });
    return coalesced > 0 ? { ...fields, coalesced } : fields;
  };
}
