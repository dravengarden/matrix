import { test } from "bun:test";
import { assert, assertEquals } from "../../tools/test-assert.ts";
import {
  hasNewOptimisticDelivery,
  hasNewerLiveUserItem,
  newestTranscriptSeq,
  shouldInterruptTranscriptViewportRestore,
  shouldShowBlockingTranscriptRestore,
} from "./transcriptRestorePolicy.ts";
import { readTranscriptSource , readStoreSource } from "./appSource.test.ts";

test("history restore blocks only when there is nothing useful to show", () => {
  assertEquals(shouldShowBlockingTranscriptRestore(true, 0, 0), true);
  assertEquals(shouldShowBlockingTranscriptRestore(true, 0, 1), false);
  assertEquals(shouldShowBlockingTranscriptRestore(true, 1, 0), false);
  assertEquals(shouldShowBlockingTranscriptRestore(false, 0, 0), false);
});

test("a just-sent prompt keeps the restore skeleton from covering it", async () => {
  const transcript = await readTranscriptSource();
  const store = await readStoreSource();
  assertEquals(
    transcript.includes("optimisticMsgs.length,"),
    true,
  );
  assertEquals(
    transcript.includes("const fromStore = pendingMessages;"),
    true,
  );
  assert(store.includes("reconcileReadyOptimistic("));
  assertEquals(
    store.includes("else if (cmid !== undefined && cached)"),
    false,
  );
  assert(store.includes("waitForPresentedState("));
  assert(store.includes("transcriptDeliveryVisible("));
});

test("a newly submitted prompt interrupts a saved viewport restore", () => {
  assertEquals(shouldInterruptTranscriptViewportRestore(true, 1), true);
  assertEquals(shouldInterruptTranscriptViewportRestore(true, 0), false);
  assertEquals(shouldInterruptTranscriptViewportRestore(false, 1), false);
});

test("a fresh local delivery is detected even when an echo keeps the count stable", () => {
  assertEquals(hasNewOptimisticDelivery(["old"], ["new"]), true);
  assertEquals(hasNewOptimisticDelivery(["old"], ["old", "new"]), true);
  assertEquals(hasNewOptimisticDelivery(["old"], ["old"]), false);
  assertEquals(hasNewOptimisticDelivery(["old"], []), false);
});

test("confirmed human rows pin only when a newer seq arrives", () => {
  assertEquals(hasNewerLiveUserItem(10, ["10", "11"]), true);
  assertEquals(hasNewerLiveUserItem(11, ["9", "11"]), false);
  assertEquals(hasNewerLiveUserItem(11, ["11"]), false);
  assertEquals(hasNewerLiveUserItem(0, ["3"]), true);
});

test("an older prompt paged into a prompt-free tail does not pin", () => {
  // A released tool-only tail (seqs 900..950) has no human prompt. Scrolling up
  // pages in prompt 640; it is older than every presented row, not a send.
  const tail = newestTranscriptSeq(["900", "925", "950"]);
  assertEquals(hasNewerLiveUserItem(tail, ["640"]), false);
  assertEquals(hasNewerLiveUserItem(tail, ["640", "951"]), true);
});

test("newest transcript seq ignores non-seq row keys", () => {
  assertEquals(newestTranscriptSeq(["12", "local-cmid", "7"]), 12);
  assertEquals(newestTranscriptSeq([]), 0);
});

test("Transcript updates newestItemSeq watermark even when a hydrated tail has no user prompts", async () => {
  const transcript = await readTranscriptSource();
  // `newestItemSeq` MUST be in the useLayoutEffect dependency list; omitting it
  // left previous.newestItemSeq stuck at 0 after empty-mount -> prompt-free tail
  // hydration, so scrolling up into an older prompt yanked the reader to bottom.
  assert(
    transcript.includes(
      "[liveUserItemSignature, newestItemSeq, optimisticDeliverySignature, pageId, sessionId]",
    ),
  );
  assert(
    transcript.includes(
      "newestItemSeq: samePage ? Math.max(previous.newestItemSeq, newestItemSeq) : newestItemSeq",
    ),
  );
});
