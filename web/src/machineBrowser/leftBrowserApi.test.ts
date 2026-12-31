import { expect, test } from "bun:test";
import { deleteLeftBrowser, validLeftBrowsers } from "./leftBrowserApi";

const profile = { machine_id: "ovh", account_id: "uuid", scope: "one" };

test("only complete rows are offered for deletion", () => {
  expect(validLeftBrowsers([profile])).toBe(true);
  expect(validLeftBrowsers([{ ...profile, scope: "" }])).toBe(false);
  expect(validLeftBrowsers([null])).toBe(false);
  expect(validLeftBrowsers({})).toBe(false);
});

test("a deletion names the profile and fails when it is not confirmed", async () => {
  const sent: unknown[] = [];
  const answer = (status: number) => (path: unknown, init?: RequestInit) => {
    sent.push([path, init?.body]);
    return Promise.resolve(new Response(null, { status }));
  };
  await deleteLeftBrowser(profile, "data", answer(200));
  expect(sent).toEqual([
    [
      "/api/provider-accounts/left-browsers/reset",
      '{"dataset":"data","machine_id":"ovh","account_id":"uuid"}',
    ],
  ]);
  await expect(deleteLeftBrowser(profile, "data", answer(409))).rejects.toThrow();
});
