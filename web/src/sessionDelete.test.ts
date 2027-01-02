import { readFile } from "node:fs/promises";
import { test } from "../../next/gui/fixture/time.ts";
import { assert, assertEquals } from "../../tools/test-assert.ts";
import { movedToTrash } from "./trashFeedback.ts";
import { isPinnedTrashRefusal } from "./trashModel";
import { readAppSource , readStoreSource } from "./appSource.test.ts";

const appSource = await readAppSource();
const storeSource = await readStoreSource();

test("session delete waits for the authoritative list and has a timeout", () => {
  assert(storeSource.includes("export function deleteSession("));
  assert(storeSource.includes('type: "delete_session"'));
  assert(storeSource.includes("deletingSessionIds"));
  assert(storeSource.includes('"Delete session"'));
  assert(storeSource.includes("NETWORK_ACTION_TIMEOUT_MS"));
  assert(storeSource.includes("Could not delete this session. Try again."));
  assertEquals(storeSource.includes("sendWithAck("), true);
});

test("a deleting session row is busy, disabled, and shows delayed progress", () => {
  assert(appSource.includes("await deleteSession(pendingDelete.id, { owner })"));
  assertEquals(appSource.includes('type: "delete_session"'), false);
  assert(appSource.includes("data-session-deleting"));
  assert(appSource.includes("deletingSessionIds.has(s.id)"));
  assert(appSource.includes("<DelayedNetworkProgress size={desktopSize(18)} />"));
  assert(appSource.includes('pointerEvents: "none"'));
  assert(appSource.includes("aria-busy={deleting || undefined}"));
});

test("a pending environment stop acknowledges deletion and keeps the row busy", () => {
  assert(storeSource.includes("session.id === sessionId && !session.closing"));
  assert(storeSource.includes("reportRetainedClosures(msg.sessions)"));
  assert(appSource.includes("deletingSessionIds.has(s.id) || s.closing === true"));
});

test("pinned workers and pinned Trash refusals open permanent deletion", async () => {
  const deleteShell = await readFile(new URL("./DeleteSessionShell.tsx", import.meta.url), "utf8");
  assert(deleteShell.includes("worker_pinned === true"));
  assert(deleteShell.includes("has not reported task state"));
  assert(deleteShell.includes("Delete permanently"));
  assert(appSource.includes("onPinnedRefusal"));
  assert(appSource.includes("sessionForPermanentDeleteFallback"));

  let fallbackTriggered = 0;
  movedToTrash(
    { id: "sess-pinned", title: "Pinned", provider: "antigravity", cwd: "/tmp", status: "running" },
    Promise.reject(
      new Error("This session has background work or its worker has not reported task state."),
    ),
    { onPinnedRefusal: () => { fallbackTriggered += 1; } },
  );
  await new Promise((resolve) => setTimeout(resolve, 0));
  assertEquals(fallbackTriggered, 1);
});


test("a blocked sub-session never offers permanent deletion of its idle parent", async () => {
  assertEquals(isPinnedTrashRefusal(new Error('Sub-session "Child" has background work or its worker has not reported task state.')), false);
  assertEquals(isPinnedTrashRefusal(new Error('"Parent" has background work.')), true);
});
