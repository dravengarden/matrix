import type { LoadingSurfaceName } from "../ui/primitives/loadingMarks";
import type { NavigationKind } from "./marks";

export type AnchorRegion = "composer" | "mobile_workbench" | "pane_header" | "sidebar_row";

/** Closed names and coarse numbers only: these are all the fields there are. */
export interface ContinuitySignals {
  blank_page: { phase: "boot" | NavigationKind; elapsed_ms: number };
  layout_jump: { region: AnchorRegion; shift_px: number; returned: boolean };
  placeholder_flash: { region: LoadingSurfaceName; visible_ms: number };
  placeholder_reentry: { region: LoadingSurfaceName; gap_ms: number };
}
export type ContinuitySignal = keyof ContinuitySignals;
export type ContinuityEmit = <Signal extends ContinuitySignal>(
  signal: Signal,
  fields: ContinuitySignals[Signal] & { count: number },
) => void;
export type ContinuityReport = <Signal extends ContinuitySignal>(
  signal: Signal,
  fields: ContinuitySignals[Signal],
) => void;

export const SIGNAL_COOLDOWN_MS = 30_000;
export const SIGNAL_PAGE_CAP = 12;

/** One report per signal and place in a cooldown, a fixed number per signal in
 * a page. `count` is how often it happened since the last report of that place. */
export function createContinuityReporter(
  now: () => number,
  emit: ContinuityEmit,
): ContinuityReport {
  const places = new Map<string, { at: number; count: number }>();
  const sent = new Map<ContinuitySignal, number>();
  return (signal, fields) => {
    const place = `${signal}:${"region" in fields ? fields.region : fields.phase}`;
    const known = places.get(place) ?? { at: -Infinity, count: 0 };
    places.set(place, known);
    known.count += 1;
    const total = sent.get(signal) ?? 0;
    const at = now();
    if (total >= SIGNAL_PAGE_CAP || at - known.at < SIGNAL_COOLDOWN_MS) return;
    sent.set(signal, total + 1);
    const { count } = known;
    known.at = at;
    known.count = 0;
    emit(signal, { ...fields, count });
  };
}
