import { expect, test } from "bun:test";
import { entryOfFile, readHomeAlarms } from "../src/home-alarm";
import { hermesEvent } from "../src/receivers";
import { parseReport } from "../src/report";
import { accepted, listed, MINUTE, newEntry, newReport, Simulation } from "./fixtures";

// As the test `an_alarm_is_handed_over_once_and_says_no_name` of Matrix has it.
const FROM_MATRIX = {
  v: 1,
  id: "5f9c1f0e-0000-4000-8000-000000000001",
  incident: "5f9c1f0e-0000-4000-8000-000000000002",
  home: "home-1",
  priority: "P2",
  kind: "work_held",
  state: "opened",
  target: { type: "session", alias: "1" },
  reason: "lane",
  work: "waits",
  counts: { pending: 14 },
  opened_at: "2025-12-24T18:13:20.000Z",
  at: "2025-12-24T18:13:20.000Z",
};

test("an alarm of Matrix is confirmed each time and told once, also after a restart", async () => {
  const fleet = new Simulation();
  const entry = newEntry(1);
  const stored = [{ incident: entry.incident, state: "opened" as const }];
  const answer = accepted("healthy", stored);
  for (let minute = 0; minute < 60; minute++) {
    expect(fleet.report("home-1", { alarms: listed(entry) })).toEqual(answer);
    await fleet.pass(MINUTE);
    if (minute === 30) fleet.restart();
  }
  expect(fleet.told).toHaveLength(1);
  expect(fleet.told[0]).toMatchObject({
    v: 1,
    incident: entry.incident,
    home: "home-1",
    priority: "P2",
    kind: "work_held",
    reason: "lane",
    work: "waits",
    state: "opened",
    target: { type: "session", alias: "1" },
    counts: { pending: 14 },
    opened_at: entry.opened_at,
  });
});

test("only the end that Matrix gives ends an alarm, never its absence", async () => {
  const fleet = new Simulation();
  const [held, tried] = [newEntry(1), newEntry(2, { reason: "attempts" })];
  await fleet.runWith(1, "home-1", listed(held, tried));
  await fleet.runWith(24 * 60, "home-1", listed());
  expect(fleet.told).toHaveLength(2);
  const ended = { ...held, state: "resolved" as const, at: "2026-01-02T00:00:00.000Z" };
  await fleet.runWith(3, "home-1", listed(ended));
  expect(fleet.summary.slice(2)).toEqual(["home-1 work_held resolved"]);
  expect(fleet.told[2]?.incident).toBe(held.incident);
  expect(fleet.told[2]?.id).not.toBe(fleet.told[0]?.id ?? "");
  // What comes late does not open it again.
  await fleet.runWith(3, "home-1", listed(held));
  expect(fleet.told).toHaveLength(3);
});

test("a beginning and its end in one report come in this order", async () => {
  const fleet = new Simulation();
  const entry = newEntry(1);
  await fleet.runWith(1, "home-1", listed({ ...entry, state: "resolved" }, entry));
  expect(fleet.told.map(({ state }) => state)).toEqual(["opened", "resolved"]);
});

test("a stuck writer ends when a later Matrix has written, not when it has only started", async () => {
  const stuck = newEntry(1, {
    kind: "writer_stuck",
    reason: "writer_stuck",
    priority: "P1",
    target: { type: "home", alias: "0" },
  });
  const idle = { ...listed(), writer_works: false };
  const fleet = new Simulation();
  await fleet.runWith(5, "home-1", { ...listed(stuck, newEntry(2)), writer_works: false });
  expect(fleet.told).toHaveLength(2);
  // Matrix is started again and has no list yet, then one that says nothing of a write.
  await fleet.runWith(3, "home-1", null);
  await fleet.runWith(60, "home-1", idle);
  expect(fleet.told).toHaveLength(2);
  // That of another Home is not touched.
  await fleet.runWith(1, "home-2", { ...listed(stuck), writer_works: false });
  await fleet.runWith(10, "home-1", { ...listed(), written_at_ms: fleet.now });
  expect(fleet.summary.slice(3)).toEqual(["home-1 writer_stuck resolved"]);
  expect(fleet.told[3]).toMatchObject({ incident: stuck.incident, opened_at: stuck.opened_at });
  // An end that comes late from the Matrix of that time is known already.
  await fleet.runWith(2, "home-1", listed({ ...stuck, state: "resolved" }));
  expect(fleet.told).toHaveLength(4);
});

test("the same number of two Homes are two alarms", async () => {
  const fleet = new Simulation();
  await fleet.runWith(2, "home-1", listed(newEntry(1)));
  await fleet.runWith(2, "home-2", listed(newEntry(1)));
  expect(fleet.summary).toEqual(["home-1 work_held opened", "home-2 work_held opened"]);
});

test("a wrong entry is counted, tells nothing, and keeps nobody from being alive", async () => {
  const good = newEntry(1);
  const wrong = [
    null,
    "planted",
    { ...good, title: "planted" },
    { ...good, incident: "planted" },
    { ...good, reason: "Planted text" },
    { ...good, target: { type: "session", alias: "planted" } },
    { ...good, target: { type: "session", alias: "1", name: "planted" } },
    { ...good, at: "planted" },
    { ...good, pending: "planted" },
  ];
  const report = { ...newReport("home-1", 1), alarms: listed(good) };
  const text = JSON.stringify({ ...report, alarms: { ...listed(), entries: [good, ...wrong] } });
  expect(parseReport(text)?.alarms).toEqual({ ...listed(good), broken: wrong.length });
  for (const alarms of ["planted", 5, [], {}, { ...listed(), title: "planted" }]) {
    expect(parseReport(JSON.stringify({ ...report, alarms }))?.alarms).toEqual({
      ...listed(),
      writer_works: false,
      broken: 1,
    });
  }

  const fleet = new Simulation();
  const alarms = { ...listed(good), broken: 1 };
  await fleet.runWith(10, "home-1", alarms);
  expect(fleet.summary).toEqual(["home-1 work_held opened"]);
  await fleet.runWith(50, "home-1", alarms);
  expect(fleet.states).toEqual({ "home-1": "healthy" });
  expect(fleet.summary.slice(1)).toEqual(["home-1 alarms_unreadable opened"]);
  expect(fleet.told[1]).toMatchObject({ priority: "P2", reason: "broken_list" });
});

test("a list that cannot be read for ten minutes is an alarm, and an empty one is not", async () => {
  const fleet = new Simulation();
  await fleet.runWith(60, "home-1", listed());
  await fleet.runWith(10, "home-1", null);
  expect(fleet.told).toEqual([]);
  // Matrix cannot read its ledger: the same.
  await fleet.runWith(5, "home-1", { ...listed(), complete: false });
  expect(fleet.summary).toEqual(["home-1 alarms_unreadable opened"]);
  expect(fleet.told[0]).toMatchObject({ priority: "P2", reason: "no_list" });
  await fleet.runWith(5, "home-1", listed());
  expect(fleet.told).toHaveLength(1);
  await fleet.runWith(5, "home-1", listed());
  expect(fleet.summary.slice(1)).toEqual(["home-1 alarms_unreadable resolved"]);
});

test("while Matrix does not answer, that is the only alarm", async () => {
  const fleet = new Simulation();
  await fleet.runWith(1, "home-1", listed());
  for (let minute = 0; minute < 30; minute++) {
    fleet.report("home-1", { alarms: null, matrix: "unreachable" });
    await fleet.pass(MINUTE);
  }
  expect(fleet.summary).toEqual(["home-1 matrix_not_answering opened"]);
  // Then the ten minutes begin.
  await fleet.runWith(10, "home-1", null);
  expect(fleet.summary).not.toContain("home-1 alarms_unreadable opened");
  await fleet.runWith(1, "home-1", null);
  expect(fleet.summary).toContain("home-1 alarms_unreadable opened");
});

test("a reporter without alarms is not missed, but one that stops to send them is", async () => {
  const fleet = new Simulation();
  await fleet.run(60, "home-1");
  expect(fleet.told).toEqual([]);
  await fleet.runWith(1, "home-1", listed());
  // One report after a start of the host is always without them.
  await fleet.run(1, "home-1");
  await fleet.runWith(60, "home-1", listed());
  expect(fleet.told).toEqual([]);
  await fleet.run(12, "home-1");
  expect(fleet.summary).toEqual(["home-1 alarms_unreadable opened"]);
  fleet.configure();
  await fleet.pass(MINUTE);
  expect(fleet.summary.slice(1)).toEqual(["home-1 alarms_unreadable resolved"]);
});

test("words of a newer Matrix are told as unknown", async () => {
  const fleet = new Simulation();
  await fleet.runWith(
    1,
    "home-1",
    listed(
      newEntry(1, { reason: "new_word", work: "new_word" }),
      newEntry(2, { kind: "new_word", priority: "P1" }),
    ),
  );
  expect(fleet.told).toMatchObject([
    { kind: "work_held", reason: "other", work: "unknown", priority: "P2" },
    { kind: "unknown", reason: "lane", priority: "P2" },
  ]);
  expect(JSON.stringify(fleet.told.map(hermesEvent))).not.toContain("new_word");
});

test("a domain that waits for a choice names the command, and ends", async () => {
  const fleet = new Simulation();
  const entry = (reason: string, state: "opened" | "resolved") =>
    newEntry(1, {
      kind: "domain_unavailable",
      priority: "P1",
      target: { type: "home", alias: "0" },
      reason,
      state,
    });
  await fleet.runWith(1, "home-1", listed(entry("holds_unavailable", "opened")));
  await fleet.runWith(1, "home-1", listed(entry("holds_unavailable", "resolved")));
  expect(fleet.told).toMatchObject([
    { kind: "domain_unavailable", state: "opened", priority: "P1", target: { alias: "home-1" } },
    { kind: "domain_unavailable", state: "resolved" },
  ]);
  const [opened, ended] = fleet.told.map(hermesEvent);
  expect(opened).toMatchObject({ title: "Matrix needs your choice: home-1" });
  expect(opened?.body).toContain("account holds");
  expect(opened?.body).toContain("`matrix operator home-domains`");
  expect(ended).toMatchObject({ title: "Ended: Matrix needs your choice: home-1" });
});

test("the file of Matrix has the form that a report needs", () => {
  const entry = entryOfFile(FROM_MATRIX);
  expect(entry).toEqual({
    incident: FROM_MATRIX.incident,
    state: "opened",
    priority: "P2",
    kind: "work_held",
    reason: "lane",
    work: "waits",
    target: { type: "session", alias: "1" },
    pending: 14,
    opened_at: FROM_MATRIX.opened_at,
    at: FROM_MATRIX.at,
  });
  expect(readHomeAlarms({ ...listed(), entries: [entry] })?.broken).toBe(0);
  expect(entryOfFile({ ...FROM_MATRIX, reason: "Planted text" })).toBeNull();
});

test("Hermes says what became of the work, and when a person has to close the episode", async () => {
  const fleet = new Simulation();
  await fleet.runWith(
    1,
    "home-1",
    listed(
      newEntry(1),
      newEntry(2, { reason: "failed_turns" }),
      newEntry(3, {
        reason: "home",
        work: "slowed",
        priority: "P1",
        target: { type: "home", alias: "3" },
      }),
      newEntry(4, { work: "counted", priority: "P3" }),
    ),
  );
  const events = fleet.told.map(hermesEvent);
  expect(events[0]).toMatchObject({
    severity: "critical",
    title: "Automatic work is slowed: home-1",
  });
  expect(events[1]).toMatchObject({
    severity: "error",
    title: "Automatic work waits: home-1",
    labels: { target: "session 1", work: "waits", pending: "14" },
  });
  expect(events[1]?.body).toStartWith(
    "One actor used up what it may do by itself. It waits until you release it on the host",
  );
  expect(events[2]?.body).toContain("close this episode yourself");
  expect(events[3]).toMatchObject({ severity: "warning" });
  expect(events[3]?.body).toEndWith("Nothing was stopped.");
});

test("alarm review: an end first still delivers the opening before the end after restart", async () => {
  const fleet = new Simulation();
  const entry = newEntry(1);
  const end = { ...entry, state: "resolved" as const, at: new Date(fleet.now).toISOString() };
  fleet.answer = "retry";
  expect(fleet.report("home-1", { alarms: listed(end) })).toEqual(
    accepted("healthy", [{ incident: entry.incident, state: "resolved" }]),
  );
  await fleet.pass(MINUTE);
  fleet.restart();
  fleet.answer = "accepted";
  await fleet.runWith(5, "home-1", listed(entry, end));
  expect(fleet.told).toMatchObject([
    {
      incident: entry.incident,
      state: "opened",
      at: entry.opened_at,
      counts: { pending: entry.pending },
    },
    { incident: entry.incident, state: "resolved", at: end.at },
  ]);
});

test("alarm review: stale writer health cannot end a newer incident even with a fresh sequence", async () => {
  const fleet = new Simulation();
  const start = fleet.now;
  const stuck = newEntry(1, { kind: "writer_stuck", reason: "writer_stuck" });
  const legacy = new Simulation();
  await legacy.runWith(1, "home-1", { ...listed(stuck), writer_works: false });
  // A retry can have a fresh envelope around an undated, older list.
  await legacy.runWith(1, "home-1", listed());
  expect(legacy.summary).toEqual(["home-1 writer_stuck opened"]);
  const sample = (written_at_ms: number, ...entries: ReturnType<typeof newEntry>[]) =>
    parseReport(
      JSON.stringify(
        newReport("home-1", fleet.now, {
          alarms: { ...listed(...entries), writer_works: entries.length === 0, written_at_ms },
        }),
      ),
    )?.alarms ?? null;
  await fleet.runWith(1, "home-1", sample(start, stuck));
  fleet.restart();
  // The stale sample was written after the stall began but before it was detected.
  await fleet.runWith(1, "home-1", sample(start - 1));
  await fleet.runWith(1, "home-1", sample(start));
  await fleet.runWith(1, "home-1", listed());
  expect(fleet.summary).toEqual(["home-1 writer_stuck opened"]);
  await fleet.runWith(1, "home-1", sample(start + 1));
  expect(fleet.summary).toEqual(["home-1 writer_stuck opened", "home-1 writer_stuck resolved"]);
});

test("alarm review: ninety days retire only finished episodes with nothing owed", async () => {
  const fleet = new Simulation();
  const open = newEntry(1);
  const finished = newEntry(2);
  const owed = newEntry(3);
  const end = (entry: typeof open) => ({ ...entry, state: "resolved" as const });
  await fleet.runWith(1, "home-1", listed(open, finished, end(finished)));
  fleet.answer = "retry";
  await fleet.runWith(1, "home-1", listed(owed, end(owed)));
  fleet.now += 91 * 24 * 60 * MINUTE;
  fleet.restart();
  await fleet.runWith(1, "home-1", listed(newEntry(4)));
  fleet.answer = "accepted";
  await fleet.runWith(12, "home-1", listed(open, finished, owed, end(owed)));
  const states = (entry: typeof open) =>
    fleet.told.filter((alarm) => alarm.incident === entry.incident).map((alarm) => alarm.state);
  expect(states(open)).toEqual(["opened"]);
  expect(states(owed)).toEqual(["opened", "resolved"]);
  expect(states(finished)).toEqual(["opened", "resolved", "opened"]);
});
