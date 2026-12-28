import { blocksToAttachments } from "./attachments";
import type { WireQueued } from "./protocol";
import type { QueuedMessage } from "./store";

// Convert a server `WireQueued` (raw ACP content blocks) into the UI shape, with
// attachments reconstructed for display / re-edit.
export function fromWire(list: WireQueued[]): QueuedMessage[] {
  return list.map((m) => ({
    id: m.id,
    ...(typeof m.wait_reason === "string" && { waitReason: m.wait_reason }),
    ...(typeof m.kept_reason === "string" && { retainedReason: m.kept_reason }),
    ...(m.revision !== undefined && { revision: m.revision }),
    text: m.text,
    attachments: blocksToAttachments(m.content, m.text),
    ...(Array.isArray(m.content) && { rawContent: m.content }),
    // Carried so an optimistic row can reconcile against its confirmed twin by
    // id. `?? undefined` keeps `exactOptionalPropertyTypes` happy.
    ...(m.cmid !== undefined && { cmid: m.cmid }),
    ...(m.schedule !== undefined && { schedule: m.schedule }),
    ...(m.origin !== undefined && { serverOrigin: m.origin }),
  }));
}
