import { test } from "bun:test";
import { renderToStaticMarkup } from "react-dom/server";
import { assert, assertEquals } from "../../tools/test-assert";
import type { ManagedCallSummary } from "./managedCalls";
import { MissingResultRow, missingResultText } from "./MissingResultStatus";

function call(id: string, missing?: boolean): ManagedCallSummary {
  return {
    call_id: id,
    purpose: "review",
    labels: { title: `Review ${id}` },
    notice_delivery: { state: "unknown", reason: "dispatch_unconfirmed" },
    ...(missing === undefined ? {} : { result_may_be_missing: missing }),
  } as unknown as ManagedCallSummary;
}

test("the session says which result may be missing and what helps", () => {
  // Whether it is missing is the Controller's answer, not a reading of the reason.
  assertEquals(missingResultText([]), null);
  assertEquals(missingResultText([call("a"), call("b", false)]), null);
  assertEquals(
    missingResultText([call("a"), call("b", true)]),
    "The agent may not have received the result of “Review B”. Send a message to continue.",
  );
  assertEquals(
    missingResultText([call("a", true), call("b", true)]),
    "The agent may not have received the results of 2 tasks. Send a message to continue.",
  );
});

test("the line is a status in the composer on both surfaces", () => {
  for (const desktop of [true, false]) {
    const html = renderToStaticMarkup(<MissingResultRow text="words" desktop={desktop} />);
    assert(html.includes("words") && html.includes('role="status"'));
  }
});
