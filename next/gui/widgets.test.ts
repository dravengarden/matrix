import { expect, test } from "bun:test";
import { widgetRequest } from "./widgets.ts";
import { shown } from "./wire.ts";

test("the original notice keeps its widget identity, revision and decision", () => {
  const widget = { widgetId: "a", stateVersion: 3, revision: 2, decided: { yes: { labels: ["Yes"] } } };
  const update = { sessionUpdate: "notice", _cowboy: { widget } };
  const frame = JSON.stringify({ type: "runtime", frame: { type: "worker_event", session_id: "n-a", event: { event: "update", update } } });
  expect(shown("n-a", { position: 2, frame })).toMatchObject({ tag: "envelope", envelope: { update } });
});

test("a widget confirmation crosses only its session route, once, including a stale answer", async () => {
  const path = "/api/sessions/n-a/widgets/report/interactions";
  const body = JSON.stringify({ revision: 2, node_id: "yes", values: [], message_sha256: "test" });
  const sent: unknown[] = [];
  const call = async (url: string, init: RequestInit) => {
    sent.push([url, init.body]);
    return Response.json({ code: "stale" }, { status: 409 });
  };
  const req = new Request("https://example.invalid" + path, { method: "POST", body });
  expect(widgetRequest(req, path.replace("report", "../b"), call)).toBeUndefined();
  expect((await widgetRequest(req, path, call))?.status).toBe(409);
  expect(sent).toEqual([["/v1/widgets/n-a/report/interactions", body]]);
});

import { artifactPath } from "./widgets.ts";
test("only protected raster image names use the service artifact reader", () => {
  const path = "/api/artifacts/" + "b".repeat(64);
  expect(artifactPath.test(path + ".png")).toBe(true);
  for (const bad of [path + ".svg", path + ".jpg/more", "/api/artifacts/../other.png"])
    expect(artifactPath.test(bad)).toBe(false);
});
