import { expect, test } from "bun:test";
import { renderToStaticMarkup } from "react-dom/server";
import { derive } from "./derive";
import type { Envelope } from "./protocol";
import { ReadOnlyAncestorItemView } from "./ReadOnlyAncestorItemView";
import { ItemView } from "./TranscriptItems";

function check(sessionId: string, optionId: string, kind: string, expected: string) {
  const events: Envelope[] = [
    { session_id: sessionId, seq: 1, kind: "permission_request", request_id: "r", tool_call: {},
      options: [
        { optionId: "other", name: "Other", kind: "allow_once" },
        { optionId, name: "My choice", kind },
      ] },
    { session_id: sessionId, seq: 2, kind: "permission_resolved", request_id: "r", option_id: optionId },
  ];
  for (const timeline of [events, structuredClone(events)]) {
    const item = derive(timeline)[0];
    if (item?.kind !== "permission") throw new Error("Missing permission");
    for (const provider of ["codex", "antigravity"]) {
      const props = { item, provider, desktop: true, selectedToolKey: null, onOpenTool: () => {} };
      for (const view of [
        <ItemView {...props} sessionId={sessionId} streaming={false} status="running" />,
        <ReadOnlyAncestorItemView {...props} originSessionId={sessionId} />,
      ]) {
        const html = renderToStaticMarkup(view);
        expect(html).toContain(`>${expected} ·`);
      }
    }
  }
}

test("permission records match the selected option kind on replay in either session", () => {
  for (const session of ["n-example", "legacy"]) {
    check(session, "deny", "reject_once", "Rejected once");
    check(session, "no", "reject_always", "Always rejected");
    check(session, "reject", "allow_once", "Allowed once");
    check(session, "yes", "allow_always", "Always allowed");
    check(session, "allow", "custom", "My choice");
  }
});

test("only legacy records retain the old fallback without a kind", () => {
  check("legacy", "reject", "", "Rejected: reject");
  check("legacy", "yes", "", "Allowed: yes");
  check("n-example", "yes", "", "My choice");
});
