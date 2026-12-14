import { test } from "bun:test";
import { renderToStaticMarkup } from "react-dom/server";
import { assert, assertStringIncludes } from "../../../tools/test-assert";
import type { PolicySource } from "../agentTools";
import { PolicyProfiles } from "./PolicyProfiles";

const agents = ["Planner", "Reviewer"].map((name) => ({ id: name, name, revision: 5 }));
function render(shared: boolean, revision: number, disabled = false) {
  const profile: PolicySource = {
    shared,
    head: { revision, concurrency: revision === 1 ? 4 : 2 },
    id: "pol-test",
    revision: 1,
    concurrency: 4,
    tool_count: 2,
    affected_agents: shared ? agents : agents.slice(0, 1),
  };
  return renderToStaticMarkup(
    <PolicyProfiles
      profiles={[profile]}
      disabled={disabled}
      onNarrow={() => {}}
      onAdopt={() => {}}
    />,
  );
}

test("private and shared edits identify the scope before saving", () => {
  assertStringIncludes(render(false, 1), "Save private revision");
  assertStringIncludes(render(true, 1), "Create shared revision");
  assert(!render(false, 1).includes("Reviewer"));
});

test("shared revisions offer separate adoption actions and lock a stale editor", () => {
  const pending = render(true, 2);
  for (const a of agents) assertStringIncludes(pending, "Adopt revision 2 for " + a.name);
  assert(!pending.includes("Create shared revision"));
  assertStringIncludes(render(true, 2, true), "disabled");
});
