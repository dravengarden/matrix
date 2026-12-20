import type { BudgetSettlement, EffectRecord } from "./types.ts";
import { validateNonnegativeInteger } from "./transition.ts";

/** Abandoning an executor leaves an unknown external result unresolved. */
export function isEffectAmbiguous(effect: EffectRecord): boolean {
  return effect.outcome === "unknown" || (effect.mayHaveSent && effect.outcome === "not_sent");
}

/** A zero charge is a receipt too. A reconciled not_applied may still be prepared. */
export function isEffectTerminal(effect: EffectRecord): boolean {
  return effect.settlement !== null;
}

/** A lost worker can restart directly only if its generation never claimed dispatch.
 * After a possible send, reconciliation records the proof by returning to prepared. */
export function canAutoRetryEffect(effect: EffectRecord): boolean {
  if (isEffectTerminal(effect)) return false;
  if (effect.execution === "worker_lost") return effect.sentGeneration !== effect.attemptGeneration;
  if (effect.execution !== "prepared") return false;
  if (!effect.mayHaveSent) return effect.outcome === "not_sent";
  return (
    (effect.class === "idempotent" && effect.outcome === "unknown") ||
    (effect.class === "authoritative" && effect.outcome === "not_applied")
  );
}

/** Record overruns in full. A cap limits admission, never the reported actual charge. */
export function computeBudgetSettlement(
  reservedMinor: number,
  actualMinor: number,
): BudgetSettlement {
  validateNonnegativeInteger("reservedMinor", reservedMinor);
  validateNonnegativeInteger("actualMinor", actualMinor);
  return {
    reservedMinor,
    actualMinor,
    refundMinor: Math.max(0, reservedMinor - actualMinor),
    overrunMinor: Math.max(0, actualMinor - reservedMinor),
  };
}
