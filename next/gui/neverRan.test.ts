import { expect, test } from "bun:test";
import { neverRan } from "./neverRan.ts";

const failure = "Command failed to run: connecting to sandbox server: exit status 1 (sandbox setup: exec /proc/self/exe: no such file or directory).";
const times = "Created At: 2026-12-29T05:41:20Z\nCompleted At: 2026-12-29T05:41:21Z\n";
const content = (text: string) => [{ type: "content", content: { type: "text", text } }];
const ask = (update: Record<string, unknown>, provider: string | undefined = "antigravity") =>
  neverRan(provider, { sessionUpdate: "tool_call_update", toolCallId: "t", status: "completed", ...update });

test("a command whose sandbox did not start never ran", () => {
  expect(ask({ content: content(failure) })).toBe(true);
  expect(ask({ kind: "execute", rawOutput: times + failure })).toBe(true);
  expect(ask({ rawOutput: { output: times + "Encountered error in step execution: " + failure }, content: content(failure) })).toBe(true);
});

test("a command that ran, or may have run, stays as reported", () => {
  const ran = "The command exited with code 0.";
  for (const update of [
    { rawOutput: { output: "Command failed to run: sample", exitCode: 0 }, content: content(ran) },
    { rawOutput: failure, content: content(ran) },
    { rawOutput: { output: failure, exitCode: 0 } },
    { rawOutput: { output: failure, exit_code: 1 } },
    { content: content(`${times}${ran}\n${failure}`) },
    { content: content(`${failure}\n${ran}`) },
    { content: content("Command failed to run: signal: killed") },
    { content: content("Command failed to run: connecting to sandbox server: context deadline exceeded") },
    { content: [...content(failure), { type: "terminal", terminalId: "1" }] },
    { kind: "read", content: content(failure) },
    { status: "in_progress", content: content(failure) },
    {},
  ]) expect([update, ask(update)]).toEqual([update, false]);
  // Another program that prints these words did run.
  for (const provider of ["codex", "grok", ""]) expect(ask({ content: content(failure) }, provider)).toBe(false);
  expect(neverRan(undefined, { sessionUpdate: "tool_call_update", status: "completed", content: content(failure) })).toBe(false);
});
