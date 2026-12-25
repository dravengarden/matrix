import { expect, spyOn, test } from "bun:test";
import type { ReportAnswer } from "../src/report";
import { MINUTE, Simulation } from "./fixtures";

test("a missing report gives one alarm, however long it lasts", async () => {
  const fleet = new Simulation();
  await fleet.run(10, "home-1");
  expect(fleet.states).toEqual({ "home-1": "healthy" });
  await fleet.pass(2 * MINUTE);
  expect(fleet.states).toEqual({ "home-1": "late" });
  await fleet.pass(11 * MINUTE);
  expect(fleet.summary).toEqual([]);
  await fleet.pass(MINUTE);
  expect(fleet.states).toEqual({ "home-1": "silent" });
  await fleet.pass(48 * 60 * MINUTE);
  expect(fleet.summary).toEqual(["home-1 home_silent opened"]);
  expect(fleet.told[0]).toMatchObject({
    v: 1,
    priority: "P1",
    reason: "no_report",
    target: { type: "home", alias: "home-1" },
    counts: { lasted_s: 900 },
  });
});

test("a node that returns ends its alarm once, after five good minutes", async () => {
  const fleet = new Simulation();
  await fleet.run(1, "home-1");
  await fleet.pass(60 * MINUTE);
  await fleet.run(5, "home-1");
  expect(fleet.states).toEqual({ "home-1": "back" });
  expect(fleet.summary).toEqual(["home-1 home_silent opened"]);
  await fleet.run(30, "home-1");
  expect(fleet.states).toEqual({ "home-1": "healthy" });
  expect(fleet.summary).toEqual(["home-1 home_silent opened", "home-1 home_silent resolved"]);
  const [opened, resolved] = fleet.told;
  expect(resolved?.incident).toBe(opened?.incident ?? "");
  expect(resolved?.id).not.toBe(opened?.id ?? "");
  await fleet.pass(16 * MINUTE);
  expect(fleet.told[2]?.incident).not.toBe(opened?.incident ?? "");
});

test("a node that comes and goes stays one incident", async () => {
  const fleet = new Simulation();
  await fleet.run(1, "home-1");
  for (let time = 0; time < 10; time++) {
    await fleet.pass(20 * MINUTE);
    await fleet.run(3, "home-1");
  }
  expect(fleet.summary).toEqual(["home-1 home_silent opened"]);
});

test("a short gap is late and gives no alarm", async () => {
  const fleet = new Simulation();
  await fleet.run(1, "home-1");
  await fleet.pass(10 * MINUTE);
  expect(fleet.states).toEqual({ "home-1": "late" });
  await fleet.run(1, "home-1");
  expect(fleet.states).toEqual({ "home-1": "healthy" });
  expect(fleet.summary).toEqual([]);
});

test("replayed and out-of-order reports are refused and do not count as life", async () => {
  const fleet = new Simulation();
  const start = fleet.now;
  await fleet.run(3, "home-1");
  const last_seq = start + 2 * MINUTE;
  for (const seq of [last_seq, last_seq - 1, 0]) {
    expect(fleet.report("home-1", { seq })).toEqual({
      accepted: false,
      reason: "replay",
      last_seq,
    });
  }
  for (let minute = 0; minute < 20; minute++) {
    fleet.report("home-1", { seq: last_seq });
    await fleet.pass(MINUTE);
  }
  expect(fleet.states).toEqual({ "home-1": "silent" });
  expect(fleet.summary).toEqual(["home-1 home_silent opened"]);
});

test("a report kept back for later is refused by its time, in both directions", async () => {
  const fleet = new Simulation();
  await fleet.run(1, "home-1");
  const now_ms = fleet.now;
  for (const skew of [-6 * MINUTE, 6 * MINUTE]) {
    expect(
      fleet.report("home-1", { sent_at_ms: now_ms + skew, seq: now_ms + 10 * MINUTE }),
    ).toEqual({ accepted: false, reason: "clock", now_ms });
  }
  expect(fleet.report("home-1", { sent_at_ms: now_ms - 4 * MINUTE })).toMatchObject({
    accepted: true,
  });
});

test("only the time of receipt decides about silence", async () => {
  const fleet = new Simulation();
  fleet.report("home-1", { sent_at_ms: fleet.now + 4 * MINUTE });
  await fleet.pass(15 * MINUTE);
  expect(fleet.summary).toEqual(["home-1 home_silent opened"]);
});

test("a receiver that is down for an hour gets each alarm once, with growing waits", async () => {
  const fleet = new Simulation();
  await fleet.run(1, "home-1");
  fleet.answer = "retry";
  await fleet.pass(15 * MINUTE);
  await fleet.run(30, "home-1");
  await fleet.pass(30 * MINUTE);
  // opened, resolved, and opened again: only the oldest of an incident is tried.
  expect(fleet.owed).toBe(3);
  expect(fleet.attempts).toBeLessThan(25);
  expect(fleet.told).toEqual([]);
  fleet.answer = "accepted";
  await fleet.pass(20 * MINUTE);
  expect(fleet.owed).toBe(0);
  const states = new Map<string, string[]>();
  for (const { incident, state } of fleet.told) {
    states.set(incident, [...(states.get(incident) ?? []), state]);
  }
  expect([...states.values()]).toEqual([["opened", "resolved"], ["opened"]]);
});

test("an end that the limit of the receiver turns away is in the log, and comes later", async () => {
  const fleet = new Simulation();
  await fleet.run(1, "home-1");
  await fleet.pass(15 * MINUTE);
  const log = spyOn(console, "warn").mockImplementation(() => undefined);
  try {
    // This is what hermesReceiver makes of a 429.
    fleet.answer = "retry";
    await fleet.run(60, "home-1");
    expect(fleet.summary).toEqual(["home-1 home_silent opened"]);
    expect(fleet.owed).toBe(1);
    expect(log.mock.calls[0]).toEqual(['{"event":"alarm_owed","outcome":"retry","attempts":1}']);
  } finally {
    log.mockRestore();
  }
  fleet.answer = "accepted";
  await fleet.run(10, "home-1");
  expect(fleet.summary).toEqual(["home-1 home_silent opened", "home-1 home_silent resolved"]);
  expect(fleet.owed).toBe(0);
});

test("a refused alarm stays owed and is tried once an hour", async () => {
  const fleet = new Simulation();
  await fleet.run(1, "home-1");
  fleet.answer = "refused";
  await fleet.pass(15 * MINUTE + 5 * 60 * MINUTE);
  expect(fleet.owed).toBe(1);
  expect(fleet.attempts).toBeLessThan(7);
});

test("a restart repeats nothing and forgets nothing", async () => {
  const fleet = new Simulation();
  await fleet.run(3, "home-1");
  fleet.restart();
  fleet.answer = "retry";
  await fleet.pass(16 * MINUTE);
  fleet.restart();
  fleet.answer = "accepted";
  await fleet.pass(60 * MINUTE);
  fleet.restart();
  expect(fleet.report("home-1", { seq: 1 })).toMatchObject({ reason: "replay" });
  await fleet.pass(60 * MINUTE);
  expect(fleet.summary).toEqual(["home-1 home_silent opened"]);
});

test("two Homes do not influence each other", async () => {
  const fleet = new Simulation();
  await fleet.run(1, "home-1");
  await fleet.run(60, "home-2");
  expect(fleet.states).toEqual({ "home-1": "silent", "home-2": "healthy" });
  expect(fleet.summary).toEqual(["home-1 home_silent opened"]);
});

test("a Matrix that hangs while its Home reports is an alarm of its own", async () => {
  const fleet = new Simulation();
  await fleet.run(5, "home-1");
  await fleet.run(3, "home-1", "unreachable");
  expect(fleet.summary).toEqual([]);
  await fleet.run(30, "home-1", "unreachable");
  expect(fleet.states).toEqual({ "home-1": "healthy" });
  expect(fleet.summary).toEqual(["home-1 matrix_not_answering opened"]);
  await fleet.run(5, "home-1");
  expect(fleet.told).toHaveLength(1);
  await fleet.run(5, "home-1");
  expect(fleet.summary[1]).toBe("home-1 matrix_not_answering resolved");
  expect(fleet.told[1]?.reason).toBe("unreachable");
});

test("a node that left the settings ends its alarm and is not missed again", async () => {
  const fleet = new Simulation();
  await fleet.run(1, "home-1");
  await fleet.pass(15 * MINUTE);
  await fleet.run(1, "home-2");
  fleet.configure("home-2");
  await fleet.run(60, "home-2");
  expect(fleet.states).toEqual({ "home-2": "healthy" });
  expect(fleet.summary).toEqual(["home-1 home_silent opened", "home-1 home_silent resolved"]);
});

test("only the Home itself ends its silence, by reports over the whole five minutes", async () => {
  const fleet = new Simulation();
  await fleet.run(1, "home-1");
  await fleet.pass(20 * MINUTE);
  for (const wait of [1, 1, 0.5, 2.6]) {
    fleet.report("home-1");
    await fleet.pass(wait * MINUTE);
  }
  // Its last report is fresh, but its reports span only two and a half minutes.
  fleet.report("home-2");
  await fleet.pass(0);
  expect(fleet.summary).toEqual(["home-1 home_silent opened"]);
  fleet.report("home-1");
  await fleet.pass(0);
  expect(fleet.summary).toEqual(["home-1 home_silent opened", "home-1 home_silent resolved"]);
});

test("old alarms that are always due again do not keep a new one waiting", async () => {
  const fleet = new Simulation();
  for (let home = 1; home <= 60; home++) fleet.report(`home-${home}`);
  await fleet.pass(14 * MINUTE);
  fleet.report("home-new");
  // Six batches, each slower than the longest wait between two attempts.
  fleet.answer = "retry";
  fleet.slow_ms = 15_000;
  await fleet.pass(16 * MINUTE);
  fleet.tried.length = 0;
  await fleet.pass(40 * MINUTE);
  expect(fleet.tried).toContain("home-new");
  expect(new Set(fleet.tried).size).toBe(61);
});

test("a Home in the settings that never reports is one alarm, 15 minutes later", async () => {
  const fleet = new Simulation();
  fleet.configure("home-1", "home-2");
  await fleet.pass(14 * MINUTE);
  expect(fleet.states).toEqual({ "home-1": "expected", "home-2": "expected" });
  await fleet.run(1, "home-2");
  fleet.configure("home-1", "home-2");
  await fleet.run(60, "home-2");
  expect(fleet.summary).toEqual(["home-1 home_silent opened"]);
  expect(fleet.told[0]?.reason).toBe("never_reported");
  expect(fleet.report("home-1")).toEqual({ accepted: true, state: "back" });
  await fleet.run(7, "home-1");
  expect(fleet.told[1]).toMatchObject({ state: "resolved", reason: "never_reported" });
});

test("a day of reports costs fewer timer writes than reports, and silence is not later", async () => {
  const fleet = new Simulation();
  await fleet.run(24 * 60, "home-1");
  expect(fleet.timerWrites).toBeLessThanOrEqual((24 * 60) / 2);
  expect(fleet.wakes).toBeLessThanOrEqual((24 * 60) / 2);
  const last = fleet.now - MINUTE;
  await fleet.pass(60 * MINUTE);
  expect(Date.parse(fleet.told[0]?.at ?? "")).toBe(last + 15 * MINUTE);
});

test("a receiver that is down for a day costs a bounded number of attempts", async () => {
  const fleet = new Simulation();
  await fleet.run(1, "home-1");
  fleet.answer = "retry";
  await fleet.pass(24 * 60 * MINUTE);
  expect(fleet.attempts).toBeLessThanOrEqual(150);
});

test("a signed number far in the future locks nobody out", async () => {
  const fleet = new Simulation();
  await fleet.run(3, "home-1");
  const clock: ReportAnswer = { accepted: false, reason: "clock", now_ms: fleet.now };
  for (const seq of [Number.MAX_SAFE_INTEGER, fleet.now + 5 * MINUTE + 1]) {
    expect(fleet.report("home-1", { seq })).toEqual(clock);
  }
  expect(fleet.report("home-1")).toMatchObject({ accepted: true });

  // At the edge it is accepted. The reporter goes on with the next number after it.
  const last_seq = fleet.now + 5 * MINUTE;
  expect(fleet.report("home-1", { seq: last_seq })).toMatchObject({ accepted: true });
  for (let minute = 1; minute <= 6; minute++) {
    await fleet.pass(MINUTE);
    const last = Math.max(last_seq + minute - 1, fleet.now - MINUTE);
    if (last >= fleet.now) {
      expect(fleet.report("home-1")).toMatchObject({ reason: "replay", last_seq: last });
    }
    const seq = Math.max(last + 1, fleet.now);
    expect(fleet.report("home-1", { seq })).toMatchObject({ accepted: true });
  }
  await fleet.pass(MINUTE);
  expect(fleet.report("home-1")).toMatchObject({ accepted: true });
});
