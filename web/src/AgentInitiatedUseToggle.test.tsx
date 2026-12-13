import { test } from "bun:test";
import { renderToStaticMarkup } from "react-dom/server";
import { assert, assertStringIncludes } from "../../tools/test-assert";
import { AgentInitiatedUseToggle } from "./AgentInitiatedUseToggle";

const render = (value: "allow" | "deny", disabled = false) =>
  renderToStaticMarkup(
    <AgentInitiatedUseToggle
      accountLabel="OpenAI API · Personal"
      value={value}
      disabled={disabled}
      onChange={() => {}}
    />,
  );

test("the switch names the account, reflects the policy and can be disabled", () => {
  const denied = render("deny");
  assertStringIncludes(denied, "Agents may start sessions with this account");
  assertStringIncludes(denied, "Agents may start sessions with OpenAI API · Personal");
  assert(!denied.includes(`checked=""`));
  assertStringIncludes(render("allow"), `checked=""`);
  assertStringIncludes(render("deny", true), "disabled");
});
