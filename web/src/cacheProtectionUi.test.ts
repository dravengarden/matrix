import { readFile } from "node:fs/promises";
import { test } from "../../next/gui/fixture/time.ts";
import { assertEquals } from "../../tools/test-assert.ts";
import { readComposerSource } from "./appSource.test.ts";

const composerSource = await readComposerSource();
const providerConfigSource = await readFile(
  new URL("./providerConfigOptions.ts", import.meta.url), "utf8",
);
const claudeDeepSeekSource = await readFile(
  new URL("../../plugins/claude-deepseek/provider.json", import.meta.url), "utf8",
);

test("large DeepSeek sessions expose bounded cache-protection status", () => {
  assertEquals(composerSource.includes('"deepseek_cache_protection"'), false);
  assertEquals(
    claudeDeepSeekSource.includes('"id": "deepseek_cache_protection"'),
    true,
  );
  assertEquals(
    claudeDeepSeekSource.includes('"availability": "idle_or_stopped"'),
    true,
  );
  assertEquals(
    providerConfigSource.includes("providerConfigOptionDisabled"),
    true,
  );
  assertEquals(
    composerSource.includes("contextUsed >= usageCacheMinHitTokens(usageAccount)"),
    true,
  );
  assertEquals(composerSource.includes("Base ${cacheBaseInterval}"), true);
  assertEquals(composerSource.includes("adaptive learning"), true);
  assertEquals(composerSource.includes("/cache-protection"), true);
  assertEquals(
    composerSource.includes("globalThis.setInterval(refresh, 60_000)"),
    true,
  );
  assertEquals(composerSource.includes("Cache protected"), true);
  assertEquals(composerSource.includes("Cache status unavailable"), true);
  assertEquals(composerSource.includes("${cacheOptionName} off"), true);
  assertEquals(composerSource.includes("${cacheOptionName} learning"), true);
  assertEquals(composerSource.includes("Cache protection off"), false);
});
