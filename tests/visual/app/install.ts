/**
 * Runs before anything else in `web/src/main.tsx` in the visual-test build
 * (see `../vite.config.ts`): puts the mock server of the stories behind the real
 * application and exposes the controls the specs drive.
 */
import { DEMO_NOW } from "../../../stories/src/runtime/mockMatrixFixtures";
import {
  installDesktopLiveCatalog,
  mockMatrixServer,
} from "../../../stories/src/runtime/mockMatrixServer";
import { activateScenario, isLiveScenario } from "../../../stories/src/runtime/activateScenario";
import { installMockRuntime } from "../../../stories/src/runtime/mockRuntime";
import type { Boot, Controls } from "./contract";
import { createControls, seedLongTranscript, seedSessions, seedUnstarted } from "./controls";

const page = globalThis as typeof globalThis & {
  matrixVisualBoot?: Boot;
  matrixVisual?: Controls;
};
const boot = page.matrixVisualBoot ?? {};

// Behind the adapter of the new service the real transport code runs instead.
if (!("matrixNewService" in page)) {
  installMockRuntime();
  installDesktopLiveCatalog();
  activateScenario(isLiveScenario(boot.scenario) ? boot.scenario : "workspace");
  seedSessions(mockMatrixServer, DEMO_NOW);
  if (boot.unstarted) seedUnstarted(mockMatrixServer, "sess-live-ui");
  else seedLongTranscript(mockMatrixServer, "sess-live-ui");
  if (boot.offline) mockMatrixServer.setConnection("offline");
  page.matrixVisual = createControls(mockMatrixServer);
}
