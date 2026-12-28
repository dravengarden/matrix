import { expect, test } from "bun:test";
import { explain } from "./explain.ts";
import { copyId } from "./fork.ts";
import { Service } from "./service.ts";
import type { Json } from "./wire.ts";

test("Explain verifies reuse, otherwise forks the exact completed answer", async () => {
  const calls: Json[] = [];
  let reply: Json = { message: "m-1", reuse: "n-old" };
  const service = new Service(async (path, init) => {
    const body: Json = JSON.parse(String(init.body));
    if (path === "/v1/repository/explain") {
      expect(body).toEqual({ session: "n-a", reuse: "n-old" });
      return Response.json(reply);
    }
    calls.push(body);
    return Response.json({ tag: "accepted", session: body["session"], operation: body["operation"] });
  });
  const body = { operation: "op", latest_completed: true, reuse: "n-old" };
  expect(await explain(service, "n-a", body)).toEqual({ state: "done", session: "n-old" });
  reply = { reuse: "n-foreign" };
  expect((await explain(service, "n-a", body)).state).toBe("refused");
  expect((await explain(service, "n-a", { ...body, config: {} })).state).toBe("refused");
  expect(calls).toEqual([]);
  reply = { message: "m-2" };
  const session = await copyId("n-a", "op");
  expect(await explain(service, "n-a", body)).toEqual({ state: "done", session });
  expect(calls).toEqual([{ tag: "fork", operation: "op", source: "n-a", session, message: "m-2" }]);
});
