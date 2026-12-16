import { test } from "bun:test";
import { assertEquals } from "../../tools/test-assert.ts";
import {
  agentOriginDisplayName,
  agentOriginSourceLabel,
  matrixOriginCaption,
  originProviderId,
} from "./promptOriginPresentation";

test("runtime notes resolve through Catalog identity with an opaque fallback", () => {
  assertEquals(agentOriginDisplayName("grok"), "grok");
  assertEquals(agentOriginDisplayName("claude-code"), "claude-code");
  assertEquals(
    originProviderId({ actor: "agent", source: "runtime", provider: "grok" }, "codex"),
    "grok",
  );
  assertEquals(
    agentOriginSourceLabel({ actor: "agent", source: "runtime" }),
    "runtime",
  );
});

test("Cowboy notes keep the existing resume and schedule captions", () => {
  assertEquals(
    matrixOriginCaption({ actor: "cowboy", source: "auto-resume" }),
    "Auto-resumed the interrupted turn",
  );
  assertEquals(
    matrixOriginCaption({ actor: "cowboy", source: "schedule" }),
    "Scheduled wakeup",
  );
  assertEquals(
    matrixOriginCaption({ actor: "cowboy", source: "session_notice" }),
    "Another session finished your message",
  );
});

test("post-edit diagnostics read as a Cowboy code intelligence note", () => {
  assertEquals(
    matrixOriginCaption({ actor: "cowboy", source: "code_intelligence" }),
    "Code intelligence after an edit",
  );
});
