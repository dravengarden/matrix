import { ThemeProvider } from "@mui/material";
import { test } from "bun:test";
import { renderToStaticMarkup } from "react-dom/server";
import { assert, assertEquals } from "../../tools/test-assert";
import type { Envelope } from "./protocol";
import { DesktopCacheGlanceView } from "./SessionCacheGlanceCue";
import { baseResponse } from "./sessionCacheMetrics.fixture";
import { hasTurnModelActivity } from "./cacheMetricsApi";
import { deriveCacheGlanceCue } from "./sessionCacheUi";
import { createMatrixTheme } from "./theme";
import { resolvedTheme, themeForAppearance } from "./ui/themes/registry";

test("the refresh signal changes once for model output and resets at turn boundaries", () => {
  const timeline: Envelope[] = [];
  function update(sessionUpdate: string) {
    timeline.push({
      kind: "update",
      session_id: "s",
      seq: timeline.length + 1,
      update: { sessionUpdate },
    });
    return hasTurnModelActivity(timeline, 0);
  }
  assert(update("agent_message_chunk"));
  assert(!update("user_message_chunk"));
  assert(!update("tool_call_update"));
  assert(update("agent_thought_chunk"));
  assert(update("agent_message_chunk"));
  assert(update("usage_update"));
  assert(!hasTurnModelActivity(timeline, timeline.length));
  timeline.push({
    kind: "turn_end",
    session_id: "s",
    seq: timeline.length + 1,
    stop_reason: "end_turn",
  });
  assert(!hasTurnModelActivity(timeline, 0));
  assert(update("usage_update"));
  assert(!update("user_message_chunk"));
  assert(update("cowboy_cache_request_observed"));
});

for (const mode of ["light", "dark"] as const) {
  test(`desktop active cache cue in ${mode} mode`, () => {
    const cue = deriveCacheGlanceCue(
      baseResponse({
        active_turn: true,
        model_idle_ms: 61 * 60_000,
        modelActivityInTurn: false,
      }),
    );
    assert(cue);
    const markup = renderToStaticMarkup(
      <ThemeProvider theme={createMatrixTheme(resolvedTheme(themeForAppearance(mode)))}>
        <DesktopCacheGlanceView cue={cue} onInspect={() => {}} />
      </ThemeProvider>,
    );
    assert(markup.includes('data-cache-glance-status="Unknown"'));
    assert(markup.includes("Active"));
    assertEquals(markup.includes("Cold"), false);
  });
}
