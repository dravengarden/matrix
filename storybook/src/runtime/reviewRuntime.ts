/**
 * Storybook Review runtime for the full-app harness. Settings are replayable
 * state, actions are one-shot; both drive the app only through the protocol
 * events the mock Matrix server emits.
 */
import {
  registerReviewRuntime,
  updateReviewArgs,
  type Json,
  type RuntimeSchema,
} from "@columbus/storybook-addon-apple-device/review";
import { activateScenario, isLiveScenario, LIVE_SCENARIOS } from "./activateScenario";
import type { LiveScenarioId } from "./mockCowboyFixtures";
import { mockMatrixServer } from "./mockCowboyServer";

/** "scenario" keeps the value the active scenario seeds. */
const SEEDED = "scenario";
const RUN_STATES = ["idle", "running", "awaiting-approval", "error", "interrupted"] as const;
const CONNECTIONS = ["online", "offline", "machine-offline"] as const;
const SPEEDS = ["slow", "normal", "fast"] as const;
const COUNTS = ["0", "1", "3", "6"] as const;
const PLAN_COUNTS = ["0", "3", "5", "8"] as const;

type RunState = (typeof RUN_STATES)[number];

interface ReviewSettings {
  scenario: LiveScenarioId;
  runState: RunState | typeof SEEDED;
  connection: (typeof CONNECTIONS)[number];
  streamSpeed: (typeof SPEEDS)[number];
  queued: string;
  drafts: string;
  planSteps: string;
}

/** Settings applied to the mock after a scenario activation, in this order. */
const SESSION_KEYS = ["queued", "drafts", "planSteps", "runState"] as const;

const SCHEMA: RuntimeSchema = {
  settings: [
    {
      key: "scenario",
      label: "Scenario",
      type: "select",
      options: [...LIVE_SCENARIOS],
      group: "Scenario",
    },
    {
      key: "runState",
      label: "Run state",
      type: "select",
      options: [SEEDED, ...RUN_STATES],
      group: "Session",
    },
    {
      key: "queued",
      label: "Queued items",
      type: "select",
      options: [SEEDED, ...COUNTS],
      group: "Session",
    },
    {
      key: "drafts",
      label: "Drafts",
      type: "select",
      options: [SEEDED, ...COUNTS],
      group: "Session",
    },
    {
      key: "planSteps",
      label: "Plan steps",
      type: "select",
      options: [SEEDED, ...PLAN_COUNTS],
      group: "Session",
    },
    {
      key: "connection",
      label: "Connection",
      type: "select",
      options: [...CONNECTIONS],
      group: "Network",
    },
    {
      key: "streamSpeed",
      label: "Stream speed",
      type: "select",
      options: [...SPEEDS],
      group: "Stream",
    },
  ],
  actions: [
    { key: "play", label: "Play stream", group: "Stream" },
    { key: "pause", label: "Pause stream", group: "Stream" },
    { key: "step", label: "Step one event", group: "Stream" },
    { key: "approval", label: "Inject approval request", group: "Inject" },
    { key: "toolCall", label: "Inject tool call", group: "Inject" },
    { key: "toolError", label: "Inject tool error", group: "Inject" },
    { key: "turnError", label: "Inject turn error", group: "Inject" },
    { key: "disconnect", label: "Disconnect", group: "Network" },
  ],
};

function oneOf<T extends string>(values: readonly T[], value: Json | undefined): T | undefined {
  return typeof value === "string" && (values as readonly string[]).includes(value)
    ? (value as T)
    : undefined;
}

function applySessionSetting(key: (typeof SESSION_KEYS)[number], value: string): void {
  if (value === SEEDED) return;
  switch (key) {
    case "queued":
      mockMatrixServer.setQueuedCount(Number(value));
      return;
    case "drafts":
      mockMatrixServer.setDraftCount(Number(value));
      return;
    case "planSteps":
      mockMatrixServer.setPlanSteps(Number(value));
      return;
    case "runState":
      mockMatrixServer.setRunState(value as RunState);
      return;
  }
}

/**
 * Register the review runtime (a no-op outside review mode). `scenario` is
 * owned by the story arg: the setting writes that arg through the bridge's
 * args path, and the story activates it.
 */
export function registerMatrixReviewRuntime(currentScenario: () => LiveScenarioId): () => void {
  const settings: ReviewSettings = {
    scenario: currentScenario(),
    runState: SEEDED,
    connection: "online",
    streamSpeed: "normal",
    queued: SEEDED,
    drafts: SEEDED,
    planSteps: SEEDED,
  };

  const reapplySessionSettings = (): void => {
    for (const key of SESSION_KEYS) applySessionSetting(key, settings[key]);
  };

  // A scenario activation resets the mock; keep the reviewer's choices on it.
  const stopListening = mockMatrixServer.onScenarioActivated(() => {
    queueMicrotask(reapplySessionSettings);
  });

  const unregister = registerReviewRuntime({
    describe: () => SCHEMA,
    currentSettings: () => ({ ...settings, scenario: currentScenario() }),
    applySettings(patch) {
      const connection = oneOf(CONNECTIONS, patch.connection);
      if (connection) {
        settings.connection = connection;
        mockMatrixServer.setConnection(connection);
      }
      const speed = oneOf(SPEEDS, patch.streamSpeed);
      if (speed) {
        settings.streamSpeed = speed;
        mockMatrixServer.setStreamSpeed(speed);
      }

      const scenario =
        isLiveScenario(patch.scenario) && patch.scenario !== currentScenario()
          ? patch.scenario
          : null;
      let reseed = false;
      for (const key of SESSION_KEYS) {
        const options: readonly string[] =
          key === "runState" ? RUN_STATES : key === "planSteps" ? PLAN_COUNTS : COUNTS;
        const value = oneOf([SEEDED, ...options], patch[key]);
        if (value === undefined || value === settings[key]) continue;
        (settings as unknown as Record<string, string>)[key] = value;
        // A scenario switch below reapplies every session setting on the
        // fresh state. Returning to the seeded value re-activates the current
        // scenario for the same reason.
        if (scenario) continue;
        if (value === SEEDED) reseed = true;
        else applySessionSetting(key, value);
      }

      if (scenario) {
        settings.scenario = scenario;
        updateReviewArgs({ scenario });
      } else if (reseed) {
        activateScenario(currentScenario());
      }
      return { ...settings, scenario: settings.scenario };
    },
    runAction(action) {
      switch (action) {
        case "play":
          mockMatrixServer.streamPlay();
          return;
        case "pause":
          mockMatrixServer.streamPause();
          return;
        case "step":
          mockMatrixServer.streamStep();
          return;
        case "approval":
          mockMatrixServer.injectApproval();
          return;
        case "toolCall":
          mockMatrixServer.injectToolCall(false);
          return;
        case "toolError":
          mockMatrixServer.injectToolCall(true);
          return;
        case "turnError":
          mockMatrixServer.injectTurnError();
          return;
        case "disconnect":
          mockMatrixServer.disconnectClients();
          return;
        default:
          throw new Error(`unknown review action: ${action}`);
      }
    },
  });

  return () => {
    unregister();
    stopListening();
    mockMatrixServer.setConnection("online");
    mockMatrixServer.setStreamSpeed("normal");
    mockMatrixServer.stream.play();
  };
}
