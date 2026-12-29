// Only currentTurnSend imports this boundary. Its front/back queue writes
// are automatic fallbacks. A deliberate Next turn uses queueActions directly.
import { newServiceOnly } from "./src/auth/probeLater";
import * as queue from "./src/store/queueActions";
import { qAdd as save } from "./src/store/queueRecovery";
import { currentTurnRequests, isConnected, notify, notifySessionMachineWait } from "./src/store/state";

export { contextSendError, continuedSends, continuedSendWaits, outgoingText } from "./src/store/queueActions";

const refusal = "Not delivered to the selected turn. Choose Next turn to queue this message.";
if (typeof window !== "undefined") {
  window.addEventListener("matrix-steer-refused", (event) => {
    if (!newServiceOnly()) return;
    event.preventDefault();
    notify(refusal);
  });
  // A refusal while no connection can carry it.
  window.addEventListener("matrix-notice", (event) => {
    if (newServiceOnly() && event instanceof CustomEvent && typeof event.detail === "string") notify(event.detail);
  });
}

// Even a fresh picker may have outlived the connection. Reject before
// making a durable receipt row for a POST we already know cannot start.
export const qAdd: typeof save = (...args) => {
  if (newServiceOnly() && (!args[4]?.currentTurn || !navigator.onLine || !isConnected()))
    refuse();
  if (newServiceOnly() && args[3].length > 0) {
    const reason = "Steer accepts text only. Choose Next turn to send pictures or files.";
    notify(reason, "warning", args[1]);
    throw new Error(reason);
  }
  const saved = save(...args);
  const id = args[4]?.cmid;
  if (newServiceOnly() && id) {
    // A slow local write can outlast the notice delay. Dispatch registers the
    // receipt promise only after that write. Observe it without delaying Send.
    const session = args[1];
    void saved.then(() => {
      const pending = currentTurnRequests.get(id);
      if (!pending) return;
      setTimeout(() => {
        if (currentTurnRequests.get(id) !== pending) return;
        const clear = notifySessionMachineWait(session, "Sending Steer. Wait for it to finish before steering again.");
        void pending.then(clear, clear);
      }, 500);
    }, () => undefined);
  }
  return saved;
};

function refuse(cmid?: string): never {
  // runAuthoredNext marks this before it calls the queue writer.
  if (cmid) queue.continuedSends.delete(cmid);
  throw new Error(refusal);
}

export const frontPrompt: typeof queue.frontPrompt = (...args) => {
  if (newServiceOnly()) refuse(args[3]);
  return queue.frontPrompt(...args);
};

export const submitPrompt: typeof queue.submitPrompt = (...args) => {
  if (newServiceOnly()) refuse(args[3]);
  return queue.submitPrompt(...args);
};

export const activateDraft: typeof queue.activateDraft = (...args) => {
  if (newServiceOnly()) refuse();
  return queue.activateDraft(...args);
};
