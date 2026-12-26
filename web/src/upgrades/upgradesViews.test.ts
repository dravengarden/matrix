import { test } from "bun:test";
import assert from "node:assert/strict";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { UpgradesDashboardView } from "./UpgradesDashboard";
import type { useUpgradesDashboard } from "./useUpgradesDashboard";
import { upgradeOverviewFixture } from "./upgradeFixture";
import { UPGRADE_TABS, type UpgradesTab } from "./upgradesModel";

type Controller = ReturnType<typeof useUpgradesDashboard>;
const noop = () => {};
function controller(tab: UpgradesTab): Controller {
  const report = upgradeOverviewFixture();
  return {
    tab,
    setTab: noop,
    filters: { machineId: null, status: "all" },
    read: { status: "ready", data: report },
    report,
    handoff: { onCopy: noop, feedback: null },
    webBundle: {
      worker: "waiting",
      loadedVersion: "fixture",
      reloadMode: "manual",
      countdownSecs: 3,
    },
    refresh: noop,
    selectMachine: noop,
    selectStatus: noop,
    inspectMachine: noop,
  };
}

function render(tab: UpgradesTab, compact = false, update?: Partial<Controller>) {
  return renderToStaticMarkup(
    createElement(UpgradesDashboardView, {
      controller: { ...controller(tab), ...update },
      compact,
    }),
  );
}

function buttonLabels(html: string) {
  return [...html.matchAll(/<button\b[^>]*aria-label="([^"]+)"/g)].map((match) => match[1]);
}

test("all four read-only views expose no mutation controls and include contextual handoffs", () => {
  for (const { value } of UPGRADE_TABS) {
    for (const compact of [false, true]) {
      const html = render(value, compact);
      assert.ok(html.includes('data-upgrades-tab="' + value + '"'));
      assert.doesNotMatch(html, /<form\b|contenteditable="true"|type="submit"|type="checkbox"/i);
      assert.doesNotMatch(
        html,
        /<button\b[^>]*aria-label="(?:Install|Uninstall|Upgrade|Reconcile|Update npm|Apply|Freeze|Delete)\b/i,
      );
      for (const button of html.matchAll(/<button\b[^>]*>(.*?)<\/button>/gs)) {
        // Actions with aria-labels, plus the two inspect destinations.
        assert.ok(
          /aria-label="(?:Copy \/matrix:upgrade|Refresh upgrades|Fleet|Plugins|Runtime &amp; Sessions|Timeline &amp; Receipts|Attention only|All|All Machines|Test Machine [AB])"/.test(
            button[0],
          ) || /Inspect (?:Plugins|Runtime)/.test(button[0]),
          button[0].slice(0, 250),
        );
      }
      assert.ok(buttonLabels(html).filter((label) => label === "Copy /matrix:upgrade").length >= 4);
      assert.match(html, /Service convergence frozen/);
      assert.match(html, /Maintenance window/);
      assert.match(html, /Incomplete Catalog/);
    }
  }
  const fleet = render("fleet");
  assert.match(fleet, /Active ACP generation/);
  assert.match(fleet, /generation-runtime-a/);
  assert.match(fleet, /Inspect Plugins/);
  const plugins = render("plugins");
  assert.match(plugins, /SDK unsupported/);
  assert.match(plugins, /Rollback retained/);
  assert.match(plugins, /Needs reconcile/);
  const runtime = render("runtime");
  assert.match(runtime, /Waiting for leased workers/);
  assert.match(runtime, /Fixture trailing session/);
  assert.match(runtime, /When idle/);
  assert.match(runtime, /Web Client Bundle/);
  assert.match(runtime, /Service worker waiting/);
});

test("auth-sync history is informational; failure/fence handoff carries the original ID", () => {
  const html = render("timeline");
  const row = (id: string) => {
    const at = html.indexOf('data-upgrade-operation="' + id + '"');
    assert.ok(at >= 0, id);
    const end = html.indexOf("data-upgrade-operation=", at + 10);
    return html.slice(at, end < 0 ? undefined : end);
  };
  const auth = row("operation-auth-pending-02");
  assert.match(auth, /Auth sync pending/);
  assert.match(auth, /data-ui-status-badge="neutral"><span>Auth sync pending<\/span>/);
  assert.doesNotMatch(
    auth,
    /Needs attention|plugins\.recovery_assessment|aria-label="Copy \/matrix:upgrade"/,
  );
  const attention = row("operation-needs-attention-01");
  assert.match(attention, /Needs attention/);
  assert.match(attention, /plugins\.machine_receipt and plugins\.recovery_assessment/);
  assert.match(attention, /aria-label="Copy \/matrix:upgrade"/);
  assert.equal(
    (html.match(/data-upgrade-operation="operation-needs-attention-01"/g) ?? []).length,
    1,
  );
  assert.match(html, /Host operator/);
  assert.match(html, /Other/);
  assert.doesNotMatch(html, /unix-uid:|actor:/);
});

test("unavailable and forbidden views show no stale data and remain explicitly refreshable", () => {
  for (const [status, text] of [
    ["forbidden", "Operators only"],
    ["controller_unavailable", "Controller unavailable"],
  ] as const) {
    const html = render("fleet", false, { read: { status }, report: null });
    assert.ok(html.includes(text));
    assert.doesNotMatch(html, /Test Machine A|Maintenance window/);
    assert.match(html, /aria-label="Refresh upgrades"/);
  }
  const html = render("plugins", false, { read: { status: "loading" } });
  assert.match(html, /Refreshing · showing previous snapshot/);
  assert.match(html, /fixture-agent/);
  assert.match(html, /data-settings-shortcut="p"/);
});

test("busy view keeps the previous snapshot and offers a retry even on first load", () => {
  const read = { status: "busy" } as const;
  const previous = render("plugins", false, { read });
  assert.match(previous, /Busy · press Refresh · previous snapshot/);
  assert.match(previous, /fixture-agent/);
  const first = render("fleet", true, { read, report: null });
  assert.match(first, /Busy · press Refresh/);
  assert.doesNotMatch(first, /Waiting for fleet evidence|previous snapshot/);
  assert.match(first, /aria-label="Refresh upgrades"/);
});

test("rules attribution stays with the displayed snapshot on desktop and touch", () => {
  const report = upgradeOverviewFixture();
  const commit = "abc1234567".repeat(4);
  for (const compact of [false, true]) {
    assert.match(
      render("fleet", compact, { report: { ...report, rules: { source: "rust" } } }),
      /Built-in Rust rules/,
    );
    const html = render("fleet", compact, {
      read: { status: "busy" },
      report: { ...report, rules: { source: "release", number: 42, commit } },
    });
    assert.match(html, /Rules release 42/);
    assert.ok(html.includes(commit));
    assert.doesNotMatch(html, /Built-in Rust rules/);
  }
});

test("signer review 5 warns on fallback and off keeps the original page", () => {
  const report = upgradeOverviewFixture();
  const rules = { source: "rust" as const, fallback: true };
  for (const compact of [false, true]) {
    assert.doesNotMatch(render("fleet", compact, { report }), /Built-in Rust rules|Rules release/);
    const html = render("fleet", compact, { report: { ...report, rules } });
    assert.ok(html.includes("Signed view unavailable") && html.includes("Built-in Rust rules"));
  }
});
