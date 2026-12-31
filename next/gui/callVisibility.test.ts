import { readObject } from "./fixture/inspect.ts";
import { isTruthy } from "./truth.ts";
import { expect, test } from "bun:test";
import { dismissCalls, visibleCalls } from "./callVisibility.ts";
import { inspect } from "./paths.ts";
import type { Call } from "./service.ts";

test("only named settled calls leave the roster and undo restores them", async () => {
  let hidden: string[] = [];
  const call: Call = (path, init) => {
    const q = readObject(init.body);
    expect(q["session"]).toBe("n-parent");
    if (path.endsWith("dismiss")) {
      expect(q["call_ids"]).toEqual(["c-one"]);
      hidden = isTruthy(q["dismissed"]) ? ["c-one"] : [];
      return Promise.resolve(Response.json({ call_ids: ["c-one"] }));
    }
    return Promise.resolve(Response.json({ call_ids: hidden }));
  };
  for (const dismissed of [true, false]) {
    const req = new Request("https://fixture.invalid/api/sessions/n-parent/calls/dismiss", {
      method: "POST", body: JSON.stringify({ dismissed, call_ids: ["c-one"] }),
    });
    expect(await inspect(req.clone())).toBe("new");
    const receipt = await dismissCalls(call, req);
    expect(await receipt.json()).toEqual({ call_ids: ["c-one"] });
    const calls = [{ call_id: "c-one" }, { call_id: "c-two" }];
    const detail = await visibleCalls(call, "n-parent", Response.json({ call: calls[0] }), req.signal);
    expect(await detail.json()).toEqual({ call: calls[0], dismissed });
    const list = await visibleCalls(call, "n-parent", Response.json({ calls }), req.signal);
    expect(await list.json()).toEqual({ calls: dismissed ? calls.slice(1) : calls });
  }
});
