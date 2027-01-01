import type { Envelope } from "./protocol";
import { isHumanPrompt, resolvePromptOrigin } from "./promptOrigin";
import { textOf } from "./deriveChunks";
import { derive, pendingPermissions } from "./derive";

/**
 * Translate a visual-row budget into the event suffix needed to preserve it.
 * ACP histories are not one-event-per-row: a single tool card can be followed
 * by many update envelopes, while message chunks coalesce into one bubble. A
 * raw event cap can therefore collapse 170 visible rows to five and make the
 * viewport auto-loader immediately fetch them again.
 */
export function retainedEventCountForRows(
  timeline: Envelope[],
  minimumEvents: number,
  minimumRows: number,
): number {
  if (timeline.length <= minimumEvents) return timeline.length;
  const items = derive(timeline);
  const firstRetained = items[Math.max(0, items.length - minimumRows)];
  if (!firstRetained) return minimumEvents;
  // A synthesized call follows its tool at seq + 0.5. Retain that tool too.
  const seq = Math.floor(Number(firstRetained.key));
  const firstIndex = timeline.findIndex((event) => event.seq === seq);
  if (firstIndex < 0) return minimumEvents;
  return Math.max(minimumEvents, timeline.length - firstIndex);
}

/**
 * Keep the recent render window plus the older events that still define live
 * session UI state. Those checkpoints are tiny and do not render transcript
 * rows, but dropping them makes Plan / slash commands / permissions disappear
 * until scrollback happens to page the event back in.
 */
export function retainTimelineState(
  timeline: readonly Envelope[],
  retain: number,
): { events: Envelope[]; recentStartSeq: number | null } {
  if (timeline.length <= retain) {
    return { events: [...timeline], recentStartSeq: timeline[0]?.seq ?? null };
  }

  const recentStart = timeline.length - retain;
  const keep = new Set<number>();
  for (let index = recentStart; index < timeline.length; index += 1) keep.add(index);

  let latestPlan = -1;
  let latestCommands = -1;
  for (let index = 0; index < timeline.length; index += 1) {
    const event = timeline[index];
    if (!event) continue;
    if (event.kind === "update") {
      if (event.update.sessionUpdate === "plan") latestPlan = index;
      if (event.update.sessionUpdate === "available_commands_update") latestCommands = index;
    }
  }

  if (latestPlan >= 0 && latestPlan < recentStart) {
    keep.add(latestPlan);
    // Preserve the first human supersession and its subsequent settlement.
    let superseded = false;
    for (let index = latestPlan + 1; index < recentStart; index += 1) {
      const event = timeline[index];
      if (!superseded && event?.kind === "update" &&
        event.update.sessionUpdate === "user_message_chunk" &&
        isHumanPrompt(resolvePromptOrigin(event.update, textOf(event.update)))) {
        keep.add(index);
        superseded = true;
      } else if (superseded && event?.kind === "turn_end") {
        keep.add(index);
        break;
      }
    }
  }
  if (latestCommands >= 0 && latestCommands < recentStart) keep.add(latestCommands);
  // Only requests still waiting (derive.ts `pendingPermissions`): carrying
  // forward one that already ended would pin a dead prompt to the session
  // for as long as it lives.
  const waiting = new Set(
    pendingPermissions(timeline as Envelope[]).map((request) => request.seq),
  );
  if (waiting.size > 0) {
    for (let index = 0; index < recentStart; index += 1) {
      const event = timeline[index];
      if (event?.kind === "permission_request" && waiting.has(event.seq)) {
        keep.add(index);
      }
    }
  }

  return {
    events: [...keep].sort((a, b) => a - b).map((index) => timeline[index]!),
    recentStartSeq: timeline[recentStart]?.seq ?? null,
  };
}
