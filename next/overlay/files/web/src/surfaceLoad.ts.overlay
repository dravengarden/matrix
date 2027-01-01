import { completeStoredShell } from "./crashRecovery";

const CHECK_MS = 20_000;
/** Files that are all here need only be evaluated. */
const SETTLE_MS = 4_000;

/** A cut can leave an import open for good: WebKit reports neither the module
 *  nor an error. Once the stored app is complete and the import still waits, it
 *  counts as failed, and the boundary opens the page again from this device. */
export function loadSurface<T>(
  load: () => Promise<T>,
  complete: () => Promise<boolean> = completeStoredShell,
  checkMs = CHECK_MS,
  settleMs = SETTLE_MS,
): Promise<T> {
  let open = true;
  const wait = (ms: number): Promise<void> => new Promise((resolve) => setTimeout(resolve, ms));
  const stuck = (async (): Promise<never> => {
    for (;;) {
      await wait(checkMs);
      const whole = open && await complete().catch(() => false);
      if (whole) await wait(settleMs);
      if (!open) return new Promise<never>(() => undefined);
      if (whole) throw new Error("Importing a module script failed: no answer.");
    }
  })();
  return Promise.race([load(), stuck]).finally(() => { open = false; });
}
