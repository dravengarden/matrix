import { test } from "bun:test";
import { assertEquals } from "../../../../tools/test-assert.ts";

test("[ci-count] Desktop prompt and reader isolate layout and style without clipping paint", async () => {
  for (const [path, marker] of [
    ["./DesktopStagePrompt.tsx", 'data-desktop-pane="prompt"'],
    ["../reader/DesktopConversationReader.tsx", 'data-desktop-region="conversation.transcript"'],
  ] as const) {
    const source = await Bun.file(new URL(path, import.meta.url)).text();
    const pane = source.split(marker)[1]?.split("}}")[0];
    assertEquals(pane?.match(/contain:\s*"([^"]+)"/)?.[1], "layout style");
  }
});
