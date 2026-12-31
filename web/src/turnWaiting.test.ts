import { test } from "bun:test";
import { assertEquals } from "../../tools/test-assert.ts";
import {
  hasOpenTool,
  hasUnresolvedPermission,
  isCurrentTurnStreamingItem,
  isTurnActivityUpdate,
  QUIET_BADGE_MIN,
  quietMinutes,
  shouldPreviewAssistantLinks,
  shouldShowQuietBadge,
  WAITING_ELAPSED_VISIBLE_SECONDS,
  waitingActivityLabel,
} from "./turnWaiting.ts";
import { derive } from "./derive.ts";
import type { Envelope } from "./protocol.ts";
import { readTranscriptSource , readStoreSource } from "./appSource.test.ts";

test("Sending never revives a completed assistant bubble before the user echo", () => {
  const completed: Envelope[] = [
    {
      session_id: "s",
      seq: 1,
      kind: "update",
      update: {
        sessionUpdate: "agent_message_chunk",
        content: { type: "text", text: "Done" },
      },
    },
    { session_id: "s", seq: 2, kind: "turn_end", stop_reason: "end_turn" },
  ];
  const previous = derive(completed).at(-1);
  assertEquals(previous?.kind, "message");
  assertEquals(isCurrentTurnStreamingItem(true, previous, completed), false);
  const timeline: Envelope[] = [...completed, {
    session_id: "s",
    seq: 3,
    kind: "lifecycle",
    status: "busy",
    detail: null,
  }];
  assertEquals(isCurrentTurnStreamingItem(true, previous, timeline), false);
  for (
    const content of [{ type: "text", text: "Next" }, {
      type: "image",
      data: "AA==",
      mimeType: "image/png",
    }]
  ) {
    const echoed: Envelope[] = [...timeline, {
      session_id: "s",
      seq: 4,
      kind: "update",
      update: { sessionUpdate: "user_message_chunk", content },
    }];
    assertEquals(isCurrentTurnStreamingItem(true, previous, echoed), false);
    assertEquals(
      isCurrentTurnStreamingItem(true, derive(echoed).at(-1), echoed),
      false,
    );
    const responding: Envelope[] = [...echoed, {
      session_id: "s",
      seq: 5,
      kind: "update",
      update: {
        sessionUpdate: "agent_message_chunk",
        content: { type: "text", text: "New reply" },
      },
    }];
    const reply = derive(responding).at(-1);
    assertEquals(isCurrentTurnStreamingItem(true, reply, responding), true);
    assertEquals(isCurrentTurnStreamingItem(false, reply, responding), false);
    for (const stop_reason of ["end_turn", "cancelled", "error: failed"]) {
      assertEquals(
        isCurrentTurnStreamingItem(true, reply, [...responding, {
          session_id: "s",
          seq: 6,
          kind: "turn_end",
          stop_reason,
        }]),
        false,
      );
    }
  }
});

test("thoughts and retained history respect canonical turn boundaries", () => {
  const thought = { key: "10", kind: "thought" };
  const busy: Envelope = {
    session_id: "s",
    seq: 9,
    kind: "lifecycle",
    status: "busy",
    detail: null,
  };
  assertEquals(isCurrentTurnStreamingItem(true, thought, [busy]), true);
  assertEquals(
    isCurrentTurnStreamingItem(true, thought, [{ ...busy, seq: 11 }]),
    false,
  );
  assertEquals(
    isCurrentTurnStreamingItem(true, thought, [{
      session_id: "s",
      seq: 11,
      kind: "update",
      update: {
        sessionUpdate: "user_message_chunk",
        content: { type: "text", text: "Next" },
      },
    }]),
    false,
  );
  assertEquals(isCurrentTurnStreamingItem(true, thought, []), true);
  assertEquals(isCurrentTurnStreamingItem(true, undefined, []), false);
});

test("the shown response can preview a link through a stale canonical turn end", () => {
  const partial: Envelope[] = [{
    kind: "update",
    session_id: "s",
    seq: 9,
    update: {
      sessionUpdate: "agent_message_chunk",
      content: { type: "text", text: "[label](https://example.test/partial" },
    },
  }];
  const reply = derive(partial).at(-1);
  const ended: Envelope[] = [...partial, {
    kind: "turn_end",
    session_id: "s",
    seq: 10,
    stop_reason: "end_turn",
  }];
  assertEquals(shouldPreviewAssistantLinks(true, true, reply, partial, partial), true);
  assertEquals(isCurrentTurnStreamingItem(false, reply, partial), false);
  assertEquals(shouldPreviewAssistantLinks(true, false, reply, partial, ended), true);
  assertEquals(shouldPreviewAssistantLinks(true, false, reply, ended, ended), false);
  assertEquals(shouldPreviewAssistantLinks(false, true, reply, partial, partial), false);
});

test("mid-turn duplicate busy lifecycle does not strip streaming state from live thought or reply", () => {
  const user: Envelope = {
    session_id: "s",
    seq: 46280,
    kind: "update",
    update: {
      sessionUpdate: "user_message_chunk",
      content: { type: "text", text: "Prompt" },
    },
  };
  const busy1: Envelope = {
    session_id: "s",
    seq: 46281,
    kind: "lifecycle",
    status: "busy",
    detail: null,
  };
  const thought1: Envelope = {
    session_id: "s",
    seq: 46282,
    kind: "update",
    update: {
      sessionUpdate: "agent_thought_chunk",
      content: { type: "text", text: "First paragraph" },
    },
  };
  const busy2: Envelope = {
    session_id: "s",
    seq: 46287,
    kind: "lifecycle",
    status: "busy",
    detail: null,
  };
  const thought2: Envelope = {
    session_id: "s",
    seq: 46288,
    kind: "update",
    update: {
      sessionUpdate: "agent_thought_chunk",
      content: { type: "text", text: "\n\nSecond paragraph" },
    },
  };

  // Even right after a mid-turn duplicate busy (before next chunk arrives)
  const midBusy = [user, busy1, thought1, busy2];
  const itemMid = derive(midBusy).at(-1);
  assertEquals(itemMid?.kind, "thought");
  assertEquals(itemMid?.key, "46282");
  assertEquals(isCurrentTurnStreamingItem(true, itemMid, midBusy), true);

  // And after subsequent thought chunks keep landing into the same thought row
  const continued = [...midBusy, thought2];
  const itemContinued = derive(continued).at(-1);
  assertEquals(itemContinued?.key, "46282");
  assertEquals(isCurrentTurnStreamingItem(true, itemContinued, continued), true);

  // Even when history before the thought was pruned, newer live chunks still prove it streams
  assertEquals(
    isCurrentTurnStreamingItem(true, itemContinued, [thought1, busy2, thought2]),
    true,
  );

  // A non-busy lifecycle (running) followed by a new busy still fences the old turn
  const fenced: Envelope[] = [
    user,
    busy1,
    thought1,
    { session_id: "s", seq: 46285, kind: "lifecycle", status: "running", detail: null },
    busy2,
  ];
  assertEquals(isCurrentTurnStreamingItem(true, itemMid, fenced), false);

  // Once turn_end arrives, streaming ends immediately
  const ended: Envelope[] = [
    ...continued,
    { session_id: "s", seq: 46290, kind: "turn_end", stop_reason: "end_turn" },
  ];
  assertEquals(isCurrentTurnStreamingItem(true, itemContinued, ended), false);
});

test("agent wait activity names the provider immediately", () => {
  assertEquals(waitingActivityLabel("Grok", 0), "Waiting for Grok…");
  assertEquals(
    waitingActivityLabel("Grok", WAITING_ELAPSED_VISIBLE_SECONDS - 1),
    "Waiting for Grok…",
  );
});

test("agent wait activity exposes elapsed seconds after a short silence", () => {
  assertEquals(
    waitingActivityLabel("Grok", WAITING_ELAPSED_VISIBLE_SECONDS),
    "Waiting for Grok · 5s",
  );
  assertEquals(waitingActivityLabel("Codex", 53), "Waiting for Codex · 53s");
});

test("Codex terminal output is turn activity, usage snapshots are not", () => {
  assertEquals(isTurnActivityUpdate("tool_call_update"), true);
  assertEquals(isTurnActivityUpdate("agent_thought_chunk"), true);
  assertEquals(isTurnActivityUpdate("usage_update"), false);
  assertEquals(isTurnActivityUpdate("session_info_update"), false);
  assertEquals(isTurnActivityUpdate("available_commands_update"), false);
  assertEquals(isTurnActivityUpdate("agent_switched"), false);
  assertEquals(isTurnActivityUpdate("context_rolled_over"), true);
});

test("hasOpenTool detects in-progress tools", () => {
  assertEquals(
    hasOpenTool([{ kind: "thought" }, { kind: "tool", status: "in_progress" }]),
    true,
  );
  assertEquals(
    hasOpenTool([{ kind: "tool", status: "completed" }, { kind: "thought" }]),
    false,
  );
});

test("a silent pending tool is still quiet; a permission is a human wait", () => {
  assertEquals(
    shouldShowQuietBadge(true, QUIET_BADGE_MIN, false),
    true,
  );
  assertEquals(
    hasUnresolvedPermission([{ kind: "permission", resolved: false }]),
    true,
  );
  assertEquals(
    shouldShowQuietBadge(true, QUIET_BADGE_MIN, true),
    false,
  );
});

test("quiet badge ignores idle time from before the current turn", () => {
  assertEquals(quietMinutes(10 * 60_000, 0), 10);
  assertEquals(shouldShowQuietBadge(true, QUIET_BADGE_MIN, false), true);
  assertEquals(shouldShowQuietBadge(true, QUIET_BADGE_MIN, true), false);
  assertEquals(shouldShowQuietBadge(false, 56, false), false);
  assertEquals(shouldShowQuietBadge(true, QUIET_BADGE_MIN - 1, false), false);
});

test("live store treats dropped Codex terminal deltas as turn activity", async () => {
  const storeSource = await readStoreSource();
  const transcriptSource = await readTranscriptSource();
  assertEquals(storeSource.includes("isTurnActivityUpdate"), true);
  assertEquals(storeSource.includes("markSessionTurnActivity"), true);
  assertEquals(storeSource.includes("sessionTurnActivityAt"), true);
  assertEquals(
    transcriptSource.includes("sessionTurnActivityAt(sessionId)"),
    true,
  );
  assertEquals(
    transcriptSource.includes("hasUnresolvedPermission(items)"),
    true,
  );
  assertEquals(
    transcriptSource.includes(
      "shouldShowQuietBadge(working, quietMin, waitingOnHuman)",
    ),
    true,
  );
});
