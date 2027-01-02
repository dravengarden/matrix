import { readFile } from "node:fs/promises";
import { test } from "bun:test";
import { assertEquals } from "../../tools/test-assert.ts";
import type { RenderItem } from "./derive.ts";
import {
  crashDetailsMatch,
  hideLiveCrashDuplicate,
  prettifyCrashDetail,
} from "./crashDetail.ts";
import { readAppSource, readTranscriptSource , readStoreSource } from "./appSource.test.ts";

const jsonDump =
  'Internal error: { "message": "You\'ve hit your usage limit. Visit https://chatgpt.com/codex/settings/usage to purchase more credits or try again at 11:45 AM.", "codexErrorInfo": "usageLimitExceeded" }';

test("usage-limit JSON dumps keep the human sentence", () => {
  assertEquals(
    prettifyCrashDetail(jsonDump),
    "You've hit your usage limit. Visit https://chatgpt.com/codex/settings/usage to purchase more credits or try again at 11:45 AM.",
  );
  assertEquals(
    crashDetailsMatch(jsonDump, prettifyCrashDetail(jsonDump)),
    true,
  );
});

test("an Antigravity turn error shows the proxy's sentence, not its closed code", () => {
  // agy-proxy's error as the worker renders it: the closed code the
  // Controller classifies, then the data with the owner-facing `message`.
  const detail = `antigravity_policy_violation:search_web: ${
    JSON.stringify(
      {
        message: "A built-in Antigravity tool ran despite Matrix's gate.",
        cowboy: { antigravity_backend: { class: "ok" }, policy_violation: "search_web" },
      },
      null,
      2,
    )
  }`;
  assertEquals(
    prettifyCrashDetail(detail),
    "A built-in Antigravity tool ran despite Matrix's gate.",
  );
});

test("a paid provider's failure names its cause", () => {
  // As the worker reported them in a guest, with made-up answers of a provider.
  const usage = ': {\n  "usage": {\n    "totalTokens": 0\n  },\n  "quota": {\n    "model_usage": []\n  }\n}';
  const messages = (status: number, type: string, message: string): string =>
    `Internal error: ${status} ${JSON.stringify({ type: "error", error: { type, message } })}${usage}`;
  const responses = (status: number, code: string, message: string): string =>
    `Internal error: OpenAI API error (${status}): ${JSON.stringify({ type: "requests", code, message })}${usage}`;
  const full = "The conversation is too long for this model. Start a new session.";
  const cut = "The answer was cut off. The connection to the provider ended early.";
  const silent = "Ended early. The provider gave no reason.";
  const cases: [string, string][] = [
    [messages(429, "rate_limit_error", "Rate limit reached"), "Provider limit reached: Rate limit reached"],
    [responses(429, "insufficient_quota", "You exceeded your quota"), "Provider limit reached: You exceeded your quota"],
    [messages(401, "authentication_error", "Key invalid"), "The provider refused the key: Key invalid"],
    [responses(403, "forbidden", "No access"), "The provider refused the key: No access"],
    [messages(402, "unknown_error", "Insufficient Balance"), "No credit left at the provider: Insufficient Balance"],
    [messages(503, "server_error", "Try later"), "The provider is not available: Try later"],
    [`Internal error: 503 status code (no body)${usage}`, "The provider is not available: 503 status code (no body)"],
    [`Internal error: Connection error.${usage}`, "The provider is not available: Connection error."],
    [messages(400, "invalid_request_error", "prompt is too long: 210000 tokens > 200000 maximum"), full],
    [`Internal error: context_length_exceeded: Your input exceeds the context window.${usage}`, full],
    ["Internal error: turn failed: prompt is too long: 210000 tokens > 200000 maximum", full],
    [`Internal error: Anthropic stream ended before message_stop${usage}`, cut],
    [`Internal error: OpenAI Responses stream ended before a terminal response event${usage}`, cut],
    ["Internal error: turn failed: DeepSeek Messages stream ended before message_stop", cut],
    [`Internal error: matrix-pi: model request failed${usage}`, silent],
    ["Internal error: turn failed: ", silent],
    // Without a status nobody guesses. The provider's own sentence stays.
    ["Internal error: turn failed: Insufficient Balance", "Insufficient Balance"],
    [messages(400, "invalid_request_error", "Unknown model"), "Unknown model"],
    // A body without a message can hold an address or a key. It is not shown.
    [`Internal error: 502 <html>key-1 at https://inner</html>${usage}`, "The provider is not available (502)."],
    [`Internal error: 400 {"detail":"key-1"}${usage}`, silent],
    ['Internal error: turn failed: {"detail":"key-1"}', silent],
  ];
  for (const [detail, text] of cases) assertEquals(prettifyCrashDetail(detail), text);
  // Another program's text that only looks alike is not touched.
  assertEquals(prettifyCrashDetail("429 Too Many Requests"), "429 Too Many Requests");
});

test("plain crash details stay as written", () => {
  assertEquals(
    prettifyCrashDetail("runtime: broken pipe"),
    "runtime: broken pipe",
  );
});

test("ACP restore timeouts become a reopen/handoff sentence", () => {
  assertEquals(
    prettifyCrashDetail(
      "agent did not complete ACP session/resume within 240s",
    ),
    "Reopening this conversation timed out. Reload to retry, or continue in a new session.",
  );
  assertEquals(
    prettifyCrashDetail(
      "worker sess-1 exited before readiness: agent did not complete ACP session/load within 60s",
    ),
    "Reopening this conversation timed out. Reload to retry, or continue in a new session.",
  );
  assertEquals(
    crashDetailsMatch(
      "agent did not complete ACP session/resume within 240s",
      "worker sess-1 exited before readiness: agent did not complete ACP session/resume within 240s",
    ),
    true,
  );
});

test("a live crash bar hides the matching trailing lifecycle row", () => {
  const items: RenderItem[] = [
    {
      kind: "message",
      role: "assistant",
      chunks: [{ type: "text", text: "You've hit your usage limit." }],
      key: "1",
    },
    {
      kind: "lifecycle",
      status: "crashed",
      detail: jsonDump,
      key: "2",
    },
  ];
  const hidden = hideLiveCrashDuplicate(items, "crashed", jsonDump);
  assertEquals(hidden.length, 1);
  assertEquals(hidden[0]?.kind, "message");
  assertEquals(hideLiveCrashDuplicate(items, "running", jsonDump), items);
});

test("a recurrent crash does not hide its earlier recovery record", () => {
  const recovered: RenderItem = {
    kind: "lifecycle", status: "crashed", detail: jsonDump, key: "1", recovered: true,
  };
  const active: RenderItem = {
    kind: "lifecycle", status: "crashed", detail: jsonDump, key: "3",
  };
  assertEquals(hideLiveCrashDuplicate([recovered, active], "crashed", jsonDump), [recovered]);
});

const overlaySource = await readFile(
  new URL("./TurnStatusOverlay.tsx", import.meta.url), "utf8",
);
const transcriptSource = await readTranscriptSource();
const appSource = await readAppSource();
const storeSource = await readStoreSource();
const protocolSource = await readFile(
  new URL("./protocol.ts", import.meta.url), "utf8",
);

test("composer overlay does not retry a crashed turn", () => {
  assertEquals(overlaySource.includes("retryTurn"), false);
  assertEquals(overlaySource.includes("Agent error"), false);
  assertEquals(transcriptSource.includes("hideLiveCrashDuplicate"), true);
  assertEquals(transcriptSource.includes("prettifyCrashDetail"), true);
});

test("interrupted turns expose status without synthetic resume controls", () => {
  assertEquals(overlaySource.includes("resumeTurn"), false);
  assertEquals(overlaySource.includes('label: "Resume"'), true);
  assertEquals(storeSource.includes('type: "resume_turn"'), false);
  assertEquals(protocolSource.includes('type: "resume_turn"'), true);
  assertEquals(
    protocolSource.includes("Deprecated rollout tombstones"),
    true,
  );
  assertEquals(appSource.includes("Auto-resume"), false);
  assertEquals(appSource.includes("AutoResumeSettings"), false);
});
