import { productSyncDatabase } from "../productSyncDatabase";
import type { ReplicaTail } from "../replica";
import { isRemovedSession, replica, rt, transcriptEpoch } from "./state";

interface Opening {
  session: string;
  epoch: number;
  dataset: string;
  tail: Promise<ReplicaTail | null>;
}
let opening: Opening | undefined;

// Overlap the one selected local read with loading the authenticated
// surface. Never start dataset discovery or publish from the speculative read.
export function prepareOpeningTail(session: string | null): void {
  const dataset = productSyncDatabase.rememberedDatasetId();
  if (!session || !dataset || rt.productSessionAbandoned || rt.openedSessionId ||
      isRemovedSession(session) || rt.state.hydrated.has(session)) return;
  const candidate = {
    session, dataset, epoch: transcriptEpoch.get(session) ?? 0,
    tail: replica.session(session).loadTail(),
  };
  opening = candidate;
  const forget = () => { if (opening === candidate) opening = undefined; };
  void candidate.tail.catch(forget);
  setTimeout(forget, 2000);
}

export function openingTail(session: string, epoch: number): Promise<ReplicaTail | null> {
  const candidate = opening;
  opening = undefined;
  if (!rt.productSessionAbandoned && rt.openedSessionId === session && !isRemovedSession(session) &&
      candidate?.session === session && candidate.epoch === epoch &&
      candidate.dataset === productSyncDatabase.adoptedDataset()?.dataset_id) return candidate.tail;
  return replica.session(session).loadTail();
}
