import { test, expect } from "bun:test";
import { account } from "./account.ts";

const hold = {
  id: "9007199254740993",
  reason: "  Review <this>  ",
  releasable: true,
};
const status = {
  owner: "person",
  login_confirmed: true,
  brake_unseen: false,
  holds: [hold],
};
test("account reads and explicit release preserve the exact shown hold", async () => {
  const sent: unknown[] = [];
  const send = async (path: string, init: RequestInit) => {
    expect(path).toBe("/v1/account");
    expect(init.credentials).toBe("same-origin");
    expect(init.redirect).toBe("error");
    sent.push(init.body);
    return Response.json(status);
  };
  expect<unknown>(await account(undefined, send)).toEqual(status);
  await account(hold, send);
  expect<unknown>(sent).toEqual([
    '{"tag":"status"}',
    JSON.stringify({ tag: "release", id: hold.id, reason: hold.reason }),
  ]);
});
test("conflict, lost release and non-person responses never repeat a write", async () => {
  for (const code of [0, 403, 409, 503]) {
    let calls = 0;
    await expect(
      account(hold, async () => {
        calls++;
        if (code === 0) throw new Error("line lost");
        return Response.json(status, { status: code });
      }),
    ).rejects.toThrow();
    expect(calls).toBe(1);
  }
  await expect(
    account({ ...hold, releasable: false }, async () => Response.json(status)),
  ).rejects.toThrow();
  await expect(
    account(undefined, async () =>
      Response.json({ ...status, holds: [{ ...hold, releasable: "yes" }] }),
    ),
  ).rejects.toThrow();
});
