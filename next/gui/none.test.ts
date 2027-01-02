import { expect, test } from "bun:test";
import { noBrowsers, noneYet, Nowhere } from "./none.ts";

// 730 of the last 1025 faults of the page were such reads. A busy session asked
// for its watches every few seconds, as the page does after any error.
test("what this service has none of is no fault, a refused change stays one", async () => {
  const session = "/api/sessions/n-a/";
  expect(await noneYet("GET", session + "watches")?.json()).toEqual({ watches: [] });
  for (const what of ["supervisor", "cache-metrics"]) {
    expect(await noneYet("GET", session + what)?.json()).toBeNull();
    expect(noneYet("PUT", session + what)).toBeUndefined();
  }
  expect(noneYet("GET", session + "unknown")).toBeUndefined();
  expect(await noBrowsers("GET", "/api/browsers")?.json()).toBeNull();
  expect(noBrowsers("POST", "/api/browsers")).toBeUndefined();
  // The accounts may have some, so this answer must not come first.
  expect(new Nowhere().answer("GET", "/api/browser-index")).toBeUndefined();
});

test("reports that nobody collects are told as lost once in a page", () => {
  const nowhere = new Nowhere();
  const send = (kind: string) => nowhere.answer("POST", "/api/telemetry/v1/" + kind);
  expect(send("logs")).toBeUndefined();
  expect([send("logs")?.status, send("metrics")?.status]).toEqual([200, 200]);
  expect(nowhere.answer("POST", "/api/telemetry/ui-logs")).toBeUndefined();
});
