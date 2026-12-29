import { expect, test } from "bun:test";
import { shown, type Frame } from "./wire.ts";

test("a command that never started is failed, one that ran is not", () => {
  const status = (update: Record<string, unknown>) => {
    const event = { event: "update", update: {
      sessionUpdate: "tool_call_update", toolCallId: "t", status: "completed", ...update,
    } };
    const result = shown("s", { position: 1, frame: JSON.stringify({
      type: "runtime",
      frame: { type: "worker_event", session_id: "s", worker_epoch: "w", sequence: 1, event },
    }) } as unknown as Frame);
    return result.tag === "envelope" && result.envelope.kind === "update"
      ? result.envelope.update["status"] : undefined;
  };
  const failure = "Command failed to run: connecting to sandbox server: exit status 1 (sandbox setup: exec /proc/self/exe: no such file or directory).";
  const times = "Created At: 2026-12-29T05:41:20Z\nCompleted At: 2026-12-29T05:41:21Z\n";
  const content = (text: string) => [{ type: "content", content: { type: "text", text } }];
  expect(status({ content: content(failure) })).toBe("failed");
  expect(status({ kind: "execute", rawOutput: times + failure })).toBe("failed");
  expect(status({ rawOutput: { output: times + "Encountered error in step execution: " + failure } })).toBe("failed");
  expect(status({ content: content(`${times}The command exited with code 0.\n${failure}`) })).toBe("completed");
  expect(status({ kind: "read", content: content(failure) })).toBe("completed");
  expect(status({ status: "in_progress", content: content(failure) })).toBe("in_progress");
});
