import { test } from "bun:test";
import assert from "node:assert/strict";
import { fetchUpgradeOverview } from "../api/upgradesApi";
import { upgradeOverviewFixture } from "./upgradeFixture";

const URL =
  "/api/upgrades/overview?compact=false&status=all&include_operations=true&operations_limit=25";

test("full overview GET has the exact v1 query, cache policy and abort signal", async () => {
  const original = globalThis.fetch;
  const fixture = upgradeOverviewFixture();
  const signal = new AbortController().signal;
  const calls: string[] = [];
  globalThis.fetch = (input, init) => {
    assert.equal(init?.method, "GET");
    assert.equal(init?.cache, "no-store");
    assert.equal(init?.signal, signal);
    assert.equal(init?.body, undefined);
    calls.push(String(input));
    return Promise.resolve(Response.json(fixture));
  };
  try {
    assert.deepEqual(await fetchUpgradeOverview(false, signal), { status: "ready", data: fixture });
    assert.equal((await fetchUpgradeOverview(true, signal)).status, "ready");
    assert.deepEqual(calls, [URL, URL + "&refresh=true"]);
  } finally {
    globalThis.fetch = original;
  }
});

test("operator denial, older Controller, HTML fallback and network/5xx errors are distinct", async () => {
  const original = globalThis.fetch;
  try {
    for (const [code, body, expected] of [
      [403, "Access denied", "forbidden"],
      [404, "Not found", "controller_unavailable"],
      [501, "Not implemented", "controller_unavailable"],
      [200, "<!doctype html><title>Older Controller</title>", "controller_unavailable"],
      [502, "<html>Bad gateway</html>", "error"],
      [503, "Journals unavailable", "error"],
      [429, "Refresh rate limited", "error"],
    ] as const) {
      globalThis.fetch = () =>
        Promise.resolve(
          new Response(body, { status: code, headers: { "content-type": "text/html" } }),
        );
      assert.equal((await fetchUpgradeOverview()).status, expected, String(code));
    }
    globalThis.fetch = async () => {
      throw new TypeError("Failed to fetch");
    };
    assert.equal((await fetchUpgradeOverview()).status, "error");
  } finally {
    globalThis.fetch = original;
  }
});

test("incompatible projections cannot look like healthy empty fleets or leak raw journal identities", async () => {
  const original = globalThis.fetch;
  const report = upgradeOverviewFixture();
  try {
    for (const body of [
      { ...report, schema: "cowboy.upgrade-overview/v2" },
      { ...report, summary: undefined },
      { ...report, operations: undefined }, // full HTTP read always includes history
      { ...report, unresolved_operations: [{ ...report.operations?.[0], terminal: true }] },
      {
        ...report,
        unresolved_operations: [
          { ...report.unresolved_operations[0], initiator: "private-user-id" },
        ],
      },
      {
        ...report,
        unresolved_operations: [
          { ...report.unresolved_operations[0], actor: { user_id: "private" } },
        ],
      },
      {
        ...report,
        machines: [
          {
            ...report.machines[0],
            plugins: [{ ...report.machines[0]!.plugins[0], drift_status: "healthy" }],
          },
        ],
      },
    ]) {
      globalThis.fetch = () => Promise.resolve(Response.json(body));
      assert.equal((await fetchUpgradeOverview()).status, "error");
    }
  } finally {
    globalThis.fetch = original;
  }
});

test("only an authenticated view capacity refusal preserves the last read", async () => {
  const original = globalThis.fetch;
  try {
    for (const status of [429, 403, 503]) {
      globalThis.fetch = () =>
        Promise.resolve(
          new Response(null, {
            status,
            headers: { "Retry-After": "2", "X-Matrix-View": "busy" },
          }),
        );
      assert.equal(
        (await fetchUpgradeOverview(true)).status,
        status === 429 ? "busy" : status === 403 ? "forbidden" : "error",
      );
    }
  } finally {
    globalThis.fetch = original;
  }
});

test("a malformed release identity cannot label a snapshot", async () => {
  const original = globalThis.fetch;
  const fixture = upgradeOverviewFixture();
  try {
    globalThis.fetch = () =>
      Promise.resolve(
        Response.json({
          ...fixture,
          rules: { source: "release", number: 1, commit: "not a commit" },
        }),
      );
    assert.equal((await fetchUpgradeOverview()).status, "error");
  } finally {
    globalThis.fetch = original;
  }
});
