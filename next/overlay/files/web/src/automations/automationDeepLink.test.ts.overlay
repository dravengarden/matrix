import { rememberReview, takeReview } from "./reviewReturn";
import { test } from "bun:test";
import { assert, assertEquals } from "../../../tools/test-assert.ts";
import {
  actionEndpointPath,
  clearAutomationDeepLinkSearch,
  parseAutomationDeepLink,
} from "./automationApi.ts";

test("parseAutomationDeepLink parses approval intent and run deep links safely", () => {
  assertEquals(
    parseAutomationDeepLink("?automation=auto_123&approval_intent=aint_456"),
    { automationId: "auto_123", intentId: "aint_456" },
  );
  assertEquals(
    parseAutomationDeepLink("?automation=auto_123&run=arun_789"),
    { automationId: "auto_123", runId: "arun_789" },
  );
  // Rejects path traversal or secret-bearing invalid params.
  assertEquals(parseAutomationDeepLink("?automation=../etc&approval_intent=aint_1"), null);
  assertEquals(parseAutomationDeepLink("?automation=auto_123"), null);
});

test("clearAutomationDeepLinkSearch strips automation params while preserving others", () => {
  assertEquals(
    clearAutomationDeepLinkSearch("?automation=auto_1&approval_intent=aint_2&session=s1"),
    "?session=s1",
  );
  assertEquals(clearAutomationDeepLinkSearch("?automation=auto_1&run=arun_2"), "");
});

test("actionEndpointPath maps all four privileged approval actions cleanly", () => {
  assertEquals(actionEndpointPath("auto_1", "approve"), "/api/automations/auto_1/approve");
  assertEquals(actionEndpointPath("auto_1", "reject"), "/api/automations/auto_1/reject");
  assertEquals(actionEndpointPath("auto_1", "resume_circuit"), "/api/automations/auto_1/resume");
  assertEquals(actionEndpointPath("auto_1", "archive"), "/api/automations/auto_1/archive");
  assert(!actionEndpointPath("auto_1", "approve").includes("token="));
});

test("sign-in returns once to the exact automation revision, with no command or token", () => {
  let saved = "";
  const store = {
    getItem: () => saved,
    setItem: (_: string, value: string) => { saved = value; },
    removeItem: () => { saved = ""; },
  };
  const review = "?automation=morning&approval_intent=approve-7";
  rememberReview(review + "&token=secret&operation_id=old", store, 100);
  assertEquals(takeReview(store, 200), review);
  assertEquals(takeReview(store, 201), "");
  rememberReview(review, store, 100);
  assertEquals(takeReview(store, 300100), "");
  for (const bad of ["//example.test", review + "&run=x", review + "%26other=1"]) {
    saved = "100:" + bad;
    assertEquals(takeReview(store, 101), "");
  }
});
