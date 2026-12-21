import { useEffect } from "react";
import { settleCrashRecovery } from "./crashRecovery";

const SETTLED_MS = 8_000;

/** Render beside the lazy surface, inside its Suspense boundary: the effect
 *  then runs only once that surface has mounted, and a crash unmounts it. */
export function CrashRecoverySettled(): null {
  useEffect(() => {
    const timer = globalThis.setTimeout(() => settleCrashRecovery(), SETTLED_MS);
    return () => globalThis.clearTimeout(timer);
  }, []);
  return null;
}
