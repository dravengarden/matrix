import { test } from "bun:test";
import assert from "node:assert/strict";
import { renderToStaticMarkup } from "react-dom/server";
import { useCreationPlacement } from "./useCreationPlacement";

type HookArgs = Parameters<typeof useCreationPlacement>;
type Agents = HookArgs[3]["agents"];

function placementError(agents: Agents, mode: "ready" | "denied" = "ready") {
  const source = { machineId: "hawk", project: undefined } as unknown as HookArgs[2];
  const choice = {
    agents,
    legacy: agents === null || agents?.length === 0,
  } as unknown as HookArgs[3];
  function Probe() {
    const access = { owner: "owner", mode, domains: [] };
    return useCreationPlacement(true, "", source, choice, access).placement.error;
  }
  return renderToStaticMarkup(<Probe />);
}

test("loading Agents is not reported as a missing Agent", () => {
  assert.equal(placementError(undefined), "");
});

test("a loaded empty Agent list and denied access still report an error", () => {
  assert.equal(placementError([]), "Choose an available Agent in Settings.");
  assert.equal(placementError(null), "Choose an available Agent in Settings.");
  assert.equal(placementError(undefined, "denied"), "Cannot access Agent placement");
});
