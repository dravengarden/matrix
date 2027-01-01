import { expect, spyOn, test } from "bun:test";
import "../store";
import { DATASET_SCHEMA, productSyncDatabase } from "../productSyncDatabase";
import { openingTail, prepareOpeningTail } from "./openingTail";
import { replica, rt } from "./state";

test("only the selected session in the original dataset and epoch claims the opening read once", async () => {
  const initial = rt.openedSessionId;
  const saved = rt.state;
  const id = "n-opening";
  const remembered = spyOn(productSyncDatabase, "rememberedDatasetId").mockReturnValue(undefined);
  const adopted = spyOn(productSyncDatabase, "adoptedDataset").mockReturnValue({
    schema: DATASET_SCHEMA, user_id: "reader", dataset_id: "one",
    database_version: 2, outbox_contract: "atomic-delta-v1",
  });
  let reads = 0;
  const session = spyOn(replica, "session").mockReturnValue({
    loadTail: async () => ({ receivedAt: ++reads, reachedStart: true, lastSeq: 0, events: [] }),
    scheduleTail() {}, loadDelivery: async () => null, saveDelivery: async () => {},
    discardTail: async () => {}, discardDelivery: async () => {}, retireDelivery: async () => {},
    discard: async () => {},
  });
  try {
    rt.state = { ...saved, sessionsLoaded: false };
    rt.openedSessionId = undefined;
    prepareOpeningTail(id);
    expect(reads).toBe(0);
    remembered.mockReturnValue("one");
    prepareOpeningTail(id);
    expect(reads).toBe(1);
    rt.openedSessionId = id;
    expect((await openingTail(id, 0))?.receivedAt).toBe(1);
    expect((await openingTail(id, 0))?.receivedAt).toBe(2);
    for (const [dataset, opened, epoch] of [["one", id, 1], ["two", id, 0], ["one", "n-other", 0]] as const) {
      rt.openedSessionId = undefined;
      remembered.mockReturnValue(dataset);
      prepareOpeningTail(id);
      const early = reads;
      rt.openedSessionId = opened;
      expect((await openingTail(opened, epoch))?.receivedAt).toBe(early + 1);
    }
  } finally {
    session.mockRestore();
    adopted.mockRestore();
    remembered.mockRestore();
    rt.openedSessionId = initial;
    rt.state = saved;
  }
});
