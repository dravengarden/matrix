import { test } from "bun:test";
import { assertEquals } from "../../../../tools/test-assert";
import { reportInputs, agentWindows } from "./IdentityUsage";
import type { UsageAccountCard } from "../../usageAccounts";

function card(id: string, root: string): UsageAccountCard {
  return {
    id,
    title: id,
    group: "anthropic",
    identity: { id: root, source: id, vendor: "anthropic", name: root },
    native: {
      account_id: id,
      provider_id: "pi",
      refreshing: false,
      passive: { days_30: { turns: 1 } },
    },
    usage: { provider: "anthropic", status: "unavailable", source: "", observed_at_ms: 0 },
  };
}

test("open Account reports refresh on passive turns, sibling observations and manual refresh only within their group", () => {
  const account = card("a", "one"),
    sibling = card("b", "one"),
    unrelated = card("c", "two");
  const inputs = (epoch = 0) => reportInputs(account, [account, sibling, unrelated], epoch);
  const original = inputs();
  unrelated.usage.observed_at_ms++;
  assertEquals(inputs(), original);
  account.native!.passive = { days_30: { turns: 2 } };
  const next = inputs();
  assertEquals(next !== original, true);
  sibling.native!.passive = { days_30: { turns: 3 } };
  const passive = inputs();
  assertEquals(passive !== next, true);
  sibling.usage.observed_at_ms++;
  assertEquals(inputs() !== passive, true);
  assertEquals(inputs() !== inputs(1), true);
});

test("expired Agent selection never substitutes totals from other Agents", () => {
  const windows = (turns: number) => ({ today: { turns }, days_7: { turns }, days_30: { turns } });
  const report = { all: windows(5), agents: { archived: windows(1) } };
  assertEquals(agentWindows(report, "archived"), windows(1));
  assertEquals(agentWindows({ ...report, agents: {} }, "archived"), windows(0));
  assertEquals(agentWindows(report, ""), windows(5));
});
