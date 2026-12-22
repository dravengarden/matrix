import { afterEach, describe, expect, it, mock } from "bun:test";
import {
  closeSwarm,
  fetchSwarmMessages,
  fetchSwarmStatus,
  killSwarmMember,
  postSwarmMessage,
  resumeSwarmMember,
  stopSwarmMember,
  type SwarmMemberRecord,
} from "./api/swarmApi";
import { countSwarmMembers } from "./useSwarm";

const originalFetch = globalThis.fetch;

afterEach(() => {
  globalThis.fetch = originalFetch;
});

function makeMember(memberId: string, state: SwarmMemberRecord["state"]): SwarmMemberRecord {
  return {
    member_id: memberId,
    swarm_id: "swm-1",
    name: `worker-${memberId}`,
    session_id: `sess-${memberId}`,
    subagent_id: `sub-${memberId}`,
    provider: "antigravity",
    preset: null,
    workspace_mode: "share",
    workspace_path: "/workspace/repo",
    branch_name: null,
    model: null,
    enable_write_tools: true,
    enable_mcp_tools: false,
    channels: ["main"],
    state,
    held: false,
    turn_count: 1,
    last_error: null,
    created_at_ms: 1,
    updated_at_ms: 1,
  };
}

describe("countSwarmMembers", () => {
  it("counts active, waiting, and total members accurately", () => {
    const counts = countSwarmMembers([
      makeMember("1", "starting"),
      makeMember("2", "working"),
      makeMember("3", "waiting"),
      makeMember("4", "killed"),
      makeMember("5", "failed"),
    ]);
    expect(counts).toEqual({ active: 2, waiting: 1, total: 5 });
  });
});

describe("swarmApi", () => {
  it("returns null on 404 status and encodes session/member IDs on immutable member endpoints", async () => {
    const seen: Array<{ url: string; method: string }> = [];
    globalThis.fetch = mock(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url =
        typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
      seen.push({ url, method: init?.method ?? "GET" });
      if (url.endsWith("/swarm") && (init?.method ?? "GET") === "GET") {
        return new Response("not found", { status: 404 });
      }
      return new Response(
        JSON.stringify({
          messages: [],
          effective_since: 0,
          highest_returned_seq: 0,
          member: makeMember("mem/1", "waiting"),
          message: { seq: 1 },
          replayed: false,
          swarm: { swarm_id: "swm-1" },
        }),
        { status: 200, headers: { "content-type": "application/json" } },
      );
    }) as unknown as typeof fetch;

    expect(await fetchSwarmStatus("sess/a")).toBeNull();
    await fetchSwarmMessages("sess/a", { channel: "backend", since: 3, limit: 25 });
    await postSwarmMessage("sess/a", { channel: "main", body: "@w1 ping" });
    await stopSwarmMember("sess/a", "mem/1");
    await resumeSwarmMember("sess/a", "mem/1");
    await killSwarmMember("sess/a", "mem/1");
    await closeSwarm("sess/a");

    expect(seen).toEqual([
      { url: "/api/sessions/sess%2Fa/swarm", method: "GET" },
      {
        url: "/api/sessions/sess%2Fa/swarm/messages?channel=backend&since=3&limit=25",
        method: "GET",
      },
      { url: "/api/sessions/sess%2Fa/swarm/messages", method: "POST" },
      { url: "/api/sessions/sess%2Fa/swarm/members/mem%2F1/stop", method: "POST" },
      { url: "/api/sessions/sess%2Fa/swarm/members/mem%2F1/resume", method: "POST" },
      { url: "/api/sessions/sess%2Fa/swarm/members/mem%2F1/kill", method: "POST" },
      { url: "/api/sessions/sess%2Fa/swarm/close", method: "POST" },
    ]);
  });

  it("surfaces structured API error messages", async () => {
    globalThis.fetch = mock(
      async () =>
        new Response(JSON.stringify({ error: { code: "conflict", message: "swarm is closing" } }), {
          status: 409,
          headers: { "content-type": "application/json" },
        }),
    ) as unknown as typeof fetch;

    await expect(closeSwarm("sess-1")).rejects.toThrow("swarm is closing");
  });
});
