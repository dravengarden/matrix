import { isTruthy } from "./truth.ts";
import type { T_RecordPage } from "../crates/service/contract.generated.ts";
type Mark = NonNullable<T_RecordPage["pause_mark"]>;
// Only follow receipts from this browser. History from another device is
// never a source of a replacement mark for a queued or repeated Resume.
export type Hold = { mark: Mark; prior: string[]; stop: boolean };
/** `direct`: sent once at most, never kept to be sent again after a cut. */
export type Observed = RequestInit & { observedHold?: string; direct?: true };
export const validMark = (value: unknown): value is Mark =>
  typeof value === "string" && /^[0-9a-f]{64}$/u.test(value);

export function receipt(mark: Mark, seen: string | undefined, stop: boolean, last?: Hold): Hold {
  const prior = new Set(last?.prior);
  if (last != null) prior.add(last.mark);
  if ((seen != null && seen !== "")) prior.add(seen);
  return { mark, prior: [...prior].slice(-32), stop };
}

export function follows(last: Hold | undefined, mark: string): boolean {
  return isTruthy(last) && last.prior.includes(mark) && last.mark !== mark;
}
