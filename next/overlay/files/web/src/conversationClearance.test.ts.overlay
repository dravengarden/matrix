import { test } from "bun:test";
import { assertEquals } from "../../tools/test-assert.ts";
import {
  beginConversationClear,
  conversationClearEnterMs,
  conversationClearExitMs,
  subscribeConversationClear,
} from "./conversationClearance.ts";
import { readTranscriptSource , readStoreSource } from "./appSource.test.ts";

const storeSource = await readStoreSource();
const transcriptSource = await readTranscriptSource();

test("Clear starts a page transition before the transcript is replaced", () => {
  const seen: string[] = [];
  const stop = subscribeConversationClear((sessionId) => {
    seen.push(sessionId);
  });
  beginConversationClear("sess-1");
  stop();
  beginConversationClear("sess-2");
  assertEquals(seen, ["sess-1"]);
  assertEquals(conversationClearExitMs, 320);
  assertEquals(conversationClearEnterMs, 280);
  assertEquals(storeSource.includes("acknowledgedCommand(command, predicate, label, send, waitForState)"), true);
  assertEquals(
    transcriptSource.includes("data-conversation-clear-phase={clearPhase === \"idle\""),
    true,
  );
  assertEquals(transcriptSource.includes("const liveItems = useMemo("), true);
  assertEquals(transcriptSource.includes("const items = exitItems ?? liveItems"), true);
});
