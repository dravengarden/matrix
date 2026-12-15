import { useEffect, useState } from "react";
import { fetchSupplyPassiveSpend, type PassiveSpendProjectionDto } from "../../api/supplyApi";

/**
 * Layer 2 owner-only passive spend loader that refreshes `/api/supply/passive-spend`
 * whenever the usage snapshot updates, ensuring owner-scoped passive spend stays
 * fresh even across global WS usage broadcasts that omit `passive`.
 */
export function useOwnerPassiveSpend(refreshKey: number | string | undefined): {
  readonly passive: PassiveSpendProjectionDto | null;
  readonly error: string | null;
} {
  const [passive, setPassive] = useState<PassiveSpendProjectionDto | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (typeof window === "undefined") return;
    const controller = new AbortController();
    void fetchSupplyPassiveSpend(controller.signal)
      .then((next) => {
        if (!controller.signal.aborted) {
          setPassive(next);
          setError(null);
        }
      })
      .catch((err: unknown) => {
        if (!controller.signal.aborted) {
          setError(err instanceof Error ? err.message : "Could not load passive spend");
        }
      });
    return () => {
      controller.abort();
    };
  }, [refreshKey]);

  return { passive, error };
}
