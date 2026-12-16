import type { SessionContext } from "../sessionContext";
import {
  editDraft,
  editQueued,
  notify,
  queuedToDraft,
  removeQueued,
  useStoreSelector,
} from "../store";
import type { QueuedMessage } from "../store/types";

export function useCanLoadForNextAgent(
  nextAgentContext: SessionContext | undefined,
  _onlyQueuedMessage: boolean | undefined,
  isConfirmed: () => boolean,
): boolean {
  return useStoreSelector(() => Boolean(nextAgentContext && isConfirmed()));
}

export type { QueuedMessage };
export { editDraft, editQueued, notify, queuedToDraft, removeQueued };

export { discardQueued, retryQueued, returnFailedQueued, useConnected } from "../store";
