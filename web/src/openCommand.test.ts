import { expect, test } from "bun:test";
import { derive } from "./derive";
import { commandActivityLabel, commandStartedAt, observeCommandTime, openCommand } from "./openCommand";
import type { Envelope, Event } from "./protocol";

const at = (seq: number, event: Event): Envelope => ({ session_id: "s", seq, ...event });
const update = (seq: number, value: Record<string, unknown> & { sessionUpdate: string }) =>
  at(seq, { kind: "update", update: value });
const open = (timeline: Envelope[]) => openCommand(derive(timeline), timeline)?.id;
const command = (seq: number, id: string) => update(seq, {
  sessionUpdate: "tool_call", toolCallId: id, kind: "execute", status: "in_progress",
  title: "just test", rawInput: { command: "just test", cwd: "/w" },
});

test("a command is open from its first row until its exit, and only in its own turn", () => {
  const running = [
    at(1, { kind: "lifecycle", status: "busy", detail: null }),
    update(2, { sessionUpdate: "user_message_chunk", content: { type: "text", text: "go" } }),
    command(3, "build"),
    update(4, { sessionUpdate: "agent_message_chunk", content: { type: "text", text: "I wait." } }),
    // A Codex MCP call is an "execute" row too, but no command.
    update(5, { sessionUpdate: "tool_call", toolCallId: "mcp", kind: "execute", status: "in_progress",
      title: "docs.search", rawInput: { server: "docs", tool: "search", arguments: {} } }),
  ];
  expect(open(running)).toBe("build");
  expect(open([...running, update(6, { sessionUpdate: "user_message_chunk",
    content: { type: "text", text: "also" }, _meta: { cowboyDelivery: "current_turn" } })])).toBe("build");
  expect(open([...running, update(6, { sessionUpdate: "tool_call_update", toolCallId: "build", status: "failed" })]))
    .toBeUndefined();
  expect(open([...running, at(6, { kind: "turn_end", stop_reason: "end_turn" }),
    at(7, { kind: "lifecycle", status: "busy", detail: null })])).toBeUndefined();
});

test("the time is the command's own, and absent when its start was not seen", () => {
  expect(commandStartedAt("s", "build")).toBeUndefined();
  expect(commandActivityLabel(undefined)).toBe("Command running");
  observeCommandTime(command(3, "build"), 1_000);
  observeCommandTime(at(4, { kind: "permission_request", request_id: "r", tool_call: { toolCallId: "build" }, options: [] }), 2_000);
  expect(commandStartedAt("s", "build")).toBeUndefined();
  observeCommandTime(at(5, { kind: "permission_resolved", request_id: "r", option_id: "allow" }), 60_000);
  // The end of a poll is an update of the same row. It must not restart the time.
  observeCommandTime(update(6, { sessionUpdate: "tool_call_update", toolCallId: "build" }), 150_000);
  expect(commandActivityLabel(720_000 - commandStartedAt("s", "build")!)).toBe("Command running · 11 min");
});
