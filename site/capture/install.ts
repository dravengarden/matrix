/**
 * Runs before the application in the capture build (see `vite.config.ts`):
 * puts the Storybook mock server, filled with the invented project, behind the
 * real Web app.
 */
import { activateScenario } from "../../storybook/src/runtime/activateScenario";
import {
  installDesktopLiveCatalog,
  mockMatrixServer,
} from "../../storybook/src/runtime/mockMatrixServer";
import { installStorybookRuntime } from "../../storybook/src/runtime/storybookRuntime";
import { setActiveSessionId } from "../../web/src/controlPlane";
import { createFerryWorld, MAIN } from "./world";

const COMMAND = "git push origin fix/winter-timetable";

installStorybookRuntime();
installDesktopLiveCatalog();
activateScenario("workspace");
mockMatrixServer.resetPreview(createFerryWorld());
setActiveSessionId(MAIN);
localStorage.setItem("matrix:active-session", MAIN);
localStorage.setItem(
  "matrix.desktop.tabs.v1",
  JSON.stringify({
    tabs: [MAIN, "sess-search"].map((key) => ({ key, pinned: false, preview: false })),
    closed: [],
  }),
);
Object.assign(mockMatrixServer, { profile: { approvalCommand: COMMAND } });
Object.assign(globalThis, { matrixCapture: { approval: () => mockMatrixServer.injectApproval() } });
