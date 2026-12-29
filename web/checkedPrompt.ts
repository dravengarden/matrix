// Only the composer queue actions use this boundary. A prompt known to be
// too large must not enter the old page's local commit watchdog. Restored
// outboxes and other producers still pass through the adapter's validator.
import { newServiceOnly } from "./src/auth/probeLater";
import * as queue from "./src/store/queueRecovery";
import { notify } from "./src/store/state";

export { discardQueued, isQueuedSend, patchMessage, reconcileOptimistic, returnFailedQueued } from "./src/store/queueRecovery";

function check(text: string): void {
  if (!newServiceOnly() || text.length * 3 <= 256 * 1024) return;
  const bytes = new TextEncoder().encode(text).length;
  if (bytes <= 256 * 1024) return;
  const reason = `Text exceeds the 256 KiB limit (${bytes} bytes). Nothing sent.`;
  notify(reason);
  throw new Error(reason);
}

export const optimisticMessage: typeof queue.optimisticMessage = (...args) => {
  if (args[3] === "composer") check(args[1]);
  return queue.optimisticMessage(...args);
};

export const qAdd: typeof queue.qAdd = (...args) => {
  const [target, , text, , options] = args;
  if (target === "queue" && options?.origin === "composer" && !options.onSaved && !options.currentTurn)
    check(text);
  return queue.qAdd(...args);
};
