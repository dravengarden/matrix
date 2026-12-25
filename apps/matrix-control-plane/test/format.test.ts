import { expect, test } from "bun:test";
import type { Alarm, Delivery } from "../src/alarm";
import { hermesEvent, hermesReceiver } from "../src/receivers";
import { MAX_REPORT_BYTES, parseReport } from "../src/report";
import { nodeKeys, receiver, receiverName, TIMING, timing } from "../src/settings";
import { newKey, newReport } from "./fixtures";

const report = newReport("home-1", 1);
const accepts = (value: unknown) => parseReport(JSON.stringify(value)) !== null;

test("a report has exactly the known fields and closed words", () => {
  expect(parseReport(JSON.stringify(report))).toEqual(report);
  expect(accepts({ ...report, release: null })).toBe(true);
  const { health, ...rest } = report;
  for (const wrong of [
    null,
    [],
    "text",
    rest,
    { ...report, title: "planted" },
    { ...report, health: { ...health, session: 1 } },
    { ...report, health: { ...health, uptime_s: "planted" } },
    { ...report, health: { ...health, uptime_s: -1 } },
    { ...report, node: "Home 1" },
    { ...report, node: "host.example" },
    { ...report, release: "planted text" },
    { ...report, matrix: "planted" },
    { ...report, seq: 1.5 },
    { ...report, seq: 2 ** 60 },
    { ...report, v: 2 },
  ]) {
    expect(accepts(wrong)).toBe(false);
  }
  expect(parseReport("{")).toBeNull();
  const longest = { ...report, node: "n".repeat(32), release: "a".repeat(40) };
  expect(JSON.stringify(longest).length * 2).toBeLessThan(MAX_REPORT_BYTES);
});

test("wrong settings are refused, not replaced by a default", () => {
  const one = newKey().pinned;
  expect(nodeKeys({ NODES: JSON.stringify({ "home-1": one }) }).get("home-1")).toBe(one);
  for (const NODES of [
    undefined,
    "",
    "{}",
    "[]",
    JSON.stringify({ "home-1": "short" }),
    JSON.stringify({ "Home 1": one }),
    JSON.stringify({ "home-1": one, "home-2": one }),
  ]) {
    expect(() => nodeKeys({ NODES })).toThrow();
  }
  expect(timing({})).toBe(TIMING);
  expect(() => timing({ TIMING: "{}" })).toThrow();
  const send = () => Promise.reject(new Error("not used"));
  const good = { HERMES_URL: "https://hermes.example", HERMES_TOKEN: "t" };
  expect(receiver(good, "hermes", send)).toBeDefined();
  for (const wrong of [
    {},
    { ...good, HERMES_URL: "http://hermes.example" },
    { ...good, HERMES_TOKEN: "" },
  ]) {
    expect(() => receiver(wrong, "hermes", send)).toThrow();
  }
  expect(receiverName({ RECEIVER: "log" })).toBe("log");
  for (const RECEIVER of [undefined, "", "other"]) {
    expect(() => receiverName({ RECEIVER })).toThrow();
  }
});

const opened: Alarm = {
  v: 1,
  id: "5f9c1f0e-0000-4000-8000-000000000001",
  incident: "5f9c1f0e-0000-4000-8000-000000000002",
  home: "home-1",
  priority: "P1",
  kind: "home_silent",
  reason: "no_report",
  state: "opened",
  target: { type: "home", alias: "home-1" },
  counts: { lasted_s: 900 },
  opened_at: "2026-01-01T00:00:00.000Z",
  at: "2026-01-01T00:00:00.000Z",
};

test("Hermes gets its own event format, never held back for a model", () => {
  expect(hermesEvent(opened)).toEqual({
    version: 1,
    id: opened.id,
    episode_key: `matrix/${opened.incident}/opened`,
    source: "matrix-control-plane",
    machine: "home-1",
    kind: "incident",
    tier: "L3",
    severity: "critical",
    triage_policy: "human_direct",
    title: "Home is silent: home-1",
    body: "The control plane gets no report from this Home.",
    labels: {
      incident: opened.incident,
      priority: "P1",
      state: "opened",
      kind: "home_silent",
      reason: "no_report",
      lasted_s: "900",
    },
    created_at: opened.at,
  });
});

test("the end of an incident goes to the same people as its beginning, but silently", () => {
  const cases = [
    ["P1", "L3", "critical"],
    ["P2", "L3", "error"],
    ["P3", "L2", "warning"],
  ] as const;
  for (const [priority, tier, severity] of cases) {
    const begin = hermesEvent({ ...opened, priority });
    expect(begin).toMatchObject({ tier, severity });
    const end = hermesEvent({ ...opened, priority, state: "resolved" });
    expect(end).toMatchObject({
      tier,
      severity: "info",
      triage_policy: "human_direct",
      title: "Ended: Home is silent: home-1",
    });
    // With the key of "opened", Hermes would only count it.
    expect(end.episode_key).toBe(`matrix/${opened.incident}/resolved`);
    expect(end.episode_key).not.toBe(begin.episode_key);
  }
});

test("only an answer that says accepted counts as accepted", async () => {
  const cases: [() => Response, Delivery][] = [
    [() => Response.json({ accepted: true, id: "x" }, { status: 202 }), "accepted"],
    [() => Response.json({ accepted: true, deduplicated: true }, { status: 202 }), "accepted"],
    [() => new Response("<html>", { status: 200 }), "refused"],
    [() => new Response(null, { status: 302 }), "refused"],
    [() => new Response(null, { status: 401 }), "refused"],
    [() => new Response(null, { status: 429 }), "retry"],
    [() => new Response(null, { status: 503 }), "retry"],
    [
      () => {
        throw new Error("no connection");
      },
      "retry",
    ],
  ];
  for (const [answer, outcome] of cases) {
    const target = hermesReceiver("https://hermes.example/api/events", "secret", (request) => {
      expect(request.headers.get("authorization")).toBe("Bearer secret");
      return Promise.try(async () => {
        const response = answer();
        return { status: response.status, text: await response.text() };
      });
    });
    expect(await target.deliver(opened)).toBe(outcome);
  }
});
