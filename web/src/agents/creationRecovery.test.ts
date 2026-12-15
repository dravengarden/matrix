import { test } from "bun:test";
import assert from "node:assert/strict";
import { CardDenied, discoverCardAccess } from "../useCardAccess";
import { PendingCreation, postCreateSession } from "../sessions/createSessionSubmit";

test("older authenticated Controllers skip the admin fallback, advertised denial stays closed", async () => {
  const original = globalThis.fetch;
  let modern = false;
  const paths: string[] = [];
  try {
    Object.assign(globalThis, {
      fetch: async (input: string) => {
        paths.push(input);
        if (input === "/api/auth/status")
          return Response.json({
            me: { user_id: "owner" },
            ...(modern ? { product_capabilities: ["agent_placement_v1", "cards_query_v1"] } : {}),
          });
        return new Response(null, { status: 401 });
      },
    });
    const discover = () => discoverCardAccess("owner", new AbortController().signal);
    assert.equal((await discover()).mode, "legacy");
    assert.deepEqual(paths, ["/api/auth/status"]);
    modern = true;
    await assert.rejects(discover(), CardDenied);
    assert.deepEqual(paths, ["/api/auth/status", "/api/auth/status", "/api/cards/query"]);
  } finally {
    globalThis.fetch = original;
  }
});

test("decode and gateway failures stay on the same receipt through pending and repeated submissions", async () => {
  const original = globalThis.fetch;
  try {
    for (const first of [
      new Response("{"),
      new Response(null, { status: 502 }),
      new Response(null, { status: 202 }),
    ]) {
      const calls: string[] = [];
      Object.assign(globalThis, {
        fetch: async (_: string, init: RequestInit) => {
          const headers = new Headers(init.headers);
          if (headers.has("matrix-receipt-only")) assert.equal(init.body, "");
          calls.push(headers.get("idempotency-key") + ":" + headers.has("matrix-receipt-only"));
          return calls.length === 1
            ? first
            : calls.length === 2
              ? new Response(null, { status: 202 })
              : Response.json({ session_id: "created" });
        },
      });
      const submit = () =>
        postCreateSession({
          separate: true,
          idempotencyKey: "first",
          payload: {
            agent_id: "agent",
            agent_revision: 3,
            context_sources: [],
            machine_id: "hawk",
            cwd: "project",
            runtime_machine_id: "ovh",
            folder_id: "",
            initial_prompt: undefined,
          },
        });
      await assert.rejects(submit(), PendingCreation);
      // Placement and project have disappeared since the write.
      assert.equal(
        (await postCreateSession({ separate: false, idempotencyKey: "first" })).session_id,
        "created",
      );
      await assert.rejects(
        postCreateSession({ separate: false, idempotencyKey: "first" }),
        /No pending creation/,
      );
      assert.deepEqual(calls, ["first:false", "first:true", "first:true"]);
    }
  } finally {
    globalThis.fetch = original;
  }
});
