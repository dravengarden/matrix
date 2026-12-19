import { test } from "bun:test";
import assert from "node:assert/strict";
import type { StageAgent } from "./agentsModel";
import { foldedAgentStatusCounts } from "./DesktopAgentsGroup";
import {
  computeInlineAgentLimit,
  computeInlineAgentMaxWidth,
  selectInlineAgentRows,
  summarizeFoldedAgents,
} from "./inlineAgentTabs";

function agent(key: string, section: StageAgent["section"]): StageAgent {
  return {
    key,
    title: key,
    detail: section,
    section,
    state: section,
    surface: { kind: "session", sessionId: key },
    sessionId: key,
  };
}

test("inline agent expansion fills free strip width and yields first to other open work tabs", () => {
  const wideEmpty = computeInlineAgentLimit({
    stripWidth: 960,
    otherTabCount: 0,
    otherTabFloor: 0,
    fold: "none",
  });
  const withTwoOtherTabs = computeInlineAgentLimit({
    stripWidth: 960,
    otherTabCount: 2,
    otherTabFloor: 194,
    fold: "none",
  });
  const narrowSplit = computeInlineAgentLimit({
    stripWidth: 380,
    otherTabCount: 1,
    otherTabFloor: 132,
    fold: "all",
  });

  assert(wideEmpty >= 4, `expected wide strip to expand >=4 inline agents, got ${wideEmpty}`);
  assert(withTwoOtherTabs < wideEmpty, "other open tabs should reduce inline agent slots first");
  assert.equal(narrowSplit, 0, "narrow split pane with other tab collapses inline agents to 0");
  assert.equal(
    computeInlineAgentLimit({
      stripWidth: Number.POSITIVE_INFINITY,
      otherTabCount: 0,
      otherTabFloor: 0,
      fold: "none",
    }),
    0,
  );
});

test("inline agent selection prioritizes working rows, then selected done rows and excludes pinned", () => {
  const rows = [
    agent("done-1", "done"),
    agent("run-1", "running"),
    agent("needs-1", "needs"),
    agent("run-2", "running"),
    agent("done-2", "done"),
  ];
  const { inline, foldedCount } = selectInlineAgentRows({
    rows,
    pinnedKeys: new Set(["needs-1"]),
    activeKey: "done-2",
    maxInline: 3,
  });
  assert.deepEqual(
    inline.map((r) => r.key),
    ["run-1", "run-2", "done-2"],
  );
  assert.equal(foldedCount, 1);
});

test("working rows take limited inline space before stale errors, and newer done rows stay ahead of older errors", () => {
  const rows = [
    agent("newer-done", "done"),
    agent("error", "failed"),
    agent("old-error", "failed"),
    agent("working", "running"),
    agent("approval", "needs"),
  ];
  const result = selectInlineAgentRows({
    rows,
    pinnedKeys: new Set(),
    activeKey: "error",
    maxInline: 2,
  });
  assert.deepEqual(
    result.inline.map((row) => row.key),
    ["approval", "working"],
  );
  assert.equal(result.foldedCount, 3);

  const recency = selectInlineAgentRows({
    rows,
    pinnedKeys: new Set(),
    activeKey: null,
    maxInline: 3,
  });
  assert.deepEqual(
    recency.inline.map((row) => row.key),
    ["approval", "working", "newer-done"],
  );
});

test("folded summary prioritizes live count and keeps completed and failed history quiet", () => {
  const history = Array.from({ length: 286 }, (_, i) => agent(`done-${i}`, "done"));
  const rows = [
    ...history,
    agent("running", "running"),
    agent("error", "failed"),
    agent("needs", "needs"),
  ];
  assert.deepEqual(summarizeFoldedAgents(rows, [], new Set()), {
    live: 2,
    text: "2",
    detail: "1 running · 1 needs you · 1 failed · 286 completed",
  });
  assert.deepEqual(summarizeFoldedAgents(rows, [rows.at(-1)!], new Set(["running"])), {
    live: 0,
    text: "287",
    detail: "1 failed · 286 completed",
  });
});

test("Agents badge counts are disjoint, folded-only, and keep failed history separate from human attention", () => {
  const rows = [
    agent("run-1", "running"),
    agent("run-2", "running"),
    agent("run-3", "running"),
    agent("needs", "needs"),
    agent("error", "failed"),
    ...Array.from({ length: 56 }, (_, i) => agent(`done-${i}`, "done")),
  ];
  assert.deepEqual(foldedAgentStatusCounts(rows, [], new Set()), {
    running: 3,
    attention: 1,
    history: 57,
  });
  assert.deepEqual(
    foldedAgentStatusCounts(rows, [rows[0]!, rows[3]!], new Set(["run-2", "done-0"])),
    {
      running: 1,
      attention: 0,
      history: 56,
    },
  );
});

test("real active sessions precede passive native tool observations even when selected", () => {
  const tool = {
    ...agent("timer", "running"),
    task: { unified: { source: "direct_native_observed", kind: "tool" } } as StageAgent["task"],
  };
  const { inline } = selectInlineAgentRows({
    rows: [tool as StageAgent, agent("child", "running"), agent("approval", "needs")],
    pinnedKeys: new Set(),
    activeKey: "timer",
    maxInline: 2,
  });
  assert.deepEqual(
    inline.map((row) => row.key),
    ["approval", "child"],
  );
});

test("each fold mode reserves Main before any inline agent, including a selected child", () => {
  for (const fold of ["none", "secondary", "all"] as const) {
    const fixed = 100 + 104 + (fold === "all" ? 96 : fold === "secondary" ? 132 : 168);
    const limit = computeInlineAgentLimit({ stripWidth: fixed + 115, otherTabCount: 0, otherTabFloor: 0, fold });
    assert.equal(limit, 0);
    const rows = [agent("child", "running")];
    assert.deepEqual(selectInlineAgentRows({ rows, pinnedKeys: new Set(), activeKey: "child", maxInline: limit }), { inline: [], foldedCount: 1 });
  }
});

test("inline agent max width expands cleanly when space is ample and shrinks smoothly as agents multiply", () => {
  const oneAgent = computeInlineAgentMaxWidth({
    stripWidth: 960,
    otherTabCount: 0,
    otherTabFloor: 0,
    fold: "none",
    inlineCount: 1,
  });
  const fourAgents = computeInlineAgentMaxWidth({
    stripWidth: 960,
    otherTabCount: 0,
    otherTabFloor: 0,
    fold: "none",
    inlineCount: 4,
  });
  assert.equal(oneAgent, 220);
  assert(fourAgents < oneAgent, `expected 4 agents (${fourAgents}) to shrink below 1 agent (${oneAgent})`);
  assert(fourAgents >= 124, `expected 4 agents (${fourAgents}) to keep readable floor 124`);
});
