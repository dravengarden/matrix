import { test, expect } from "bun:test";
import { classify, inspect } from "./paths.ts";
const ask = (path: string, body?: BodyInit, type = "application/json") =>
  inspect(
    new Request(
      "https://fixture.invalid/api/" + path,
      body === undefined ? {} : { method: "POST", headers: { "content-type": type }, body },
    ),
  );

test("HTTP paths, queries and payloads must agree on a single destination", async () => {
  expect(await ask("sessions/n-a/bootstrap?since_seq=1")).toBe("new");
  expect(await ask("history/%6E-b?before_seq=33")).toBe("new");
  expect(await ask("sessions/n-a/calls")).toBe("new");
  expect(await ask("sessions/n-a/calls/c-1")).toBe("new");
  expect(await ask("sessions/n-a/calls/dismiss", "{}")).toBe("refused");
  expect(await ask("sessions/n-a/calls", "{}")).toBe("refused");
  expect(await ask("sessions/sess-b/hibernate")).toBe("old");
  expect(await ask("sessions/sess-b/info", JSON.stringify({ text: "n-a" }))).toBe("old");
  for (const path of [
    "unknown/n-x",
    "unknown?q=n-x",
    "unknown?session_id=%256e-x",
    "unknown?session=sess-b&session=n-x",
    "sessions/n-a/files",
    "sessions/n-a/info?all=1",
    "sessions/n-a/calls/approval",
    "sessions/n-a/calls/c-1/cancel",
    "sessions/n-a/bootstrap?session=sess-a",
    "sessions/sess-b/info?target=n-x",
    "history/n-x%2Fy",
    "history/%FF",
  ]) {
    expect(await ask(path)).toBe("refused");
  }
  for (const data of [
    { session_id: "n-q" },
    { other: { sessions: ["sess-b", "n-q"] } },
    { target_session_id: "n-a" },
    { "n-a": true },
  ]) {
    expect(await ask("sessions/sess-b/info", JSON.stringify(data))).toBe("refused");
    expect(await ask("unknown", JSON.stringify(data))).toBe("refused");
  }
  expect(await ask("unknown", "session_id=n-q", "application/x-www-form-urlencoded")).toBe(
    "refused",
  );
  expect(await ask("unknown", "{")).toBe("refused");
  expect(await ask("sessions", '{"provider":"codex"}')).toBe("create");
  expect(classify("/api/unknown")).toBe("unknown");
});

test("present history version queries and mixed socket addresses", async () => {
  expect(await ask("history/n-a?before_seq=8&v=1")).toBe("new");
  expect(await ask("history/n-a?before_seq=8&v=n-b")).toBe("refused");
});
test("ordinary prose, drafts and file names are not session destinations", async () => {
  for (const body of ["n-th", "fib(n-1)", "100%ab", "the n-th item"]) {
    expect(await ask("drafts/mutations", JSON.stringify({ change: { type: "write", body } }))).toBe(
      "old",
    );
    expect(await ask("sessions/sess-a/info", JSON.stringify({ caption: "take " + body }))).toBe(
      "old",
    );
  }
  expect(await ask("code/sessions/sess-a/file?path=src/n-gram.ts")).toBe("old");
  expect(await ask("code/sessions/sess-a/file?path=n-gram.ts&target_session_id=n-2")).toBe(
    "refused",
  );
  expect(
    await ask("sessions/sess-a/info", JSON.stringify({ text: "n-x", other: { target: "n-x" } })),
  ).toBe("refused");
});
