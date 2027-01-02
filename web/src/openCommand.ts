// The command of the current turn that is still open, for the status line.
// Evidence is the command's own transcript row: Codex keeps it in progress
// until the process exits, also while it runs in the background. A poll of it
// is only reported when the poll ends, so the row is the earliest signal.

import { isSteeringEcho, toolCallIdOf } from "./deriveTailSelectors";
import type { RenderItem } from "./derive";
import type { Envelope } from "./protocol";
import { extractRawShellCommand } from "./tools/shellPreview";

// Rows carry no time. Only a start that arrived live has a known one; after a
// reload the command is still known to run, but not since when.
const starts = new Map<string, Map<string, number>>();
const asked = new Map<string, Map<string, string>>();

function entry<T>(all: Map<string, Map<string, T>>, session: string): Map<string, T> {
  const known = all.get(session) ?? new Map<string, T>();
  all.set(session, known);
  return known;
}

/** Follow one newly received live event, never a snapshot or history page. */
export function observeCommandTime(event: Envelope, now = Date.now()): void {
  const session = event.session_id;
  switch (event.kind) {
    case "update": {
      const id = toolCallIdOf(event.update);
      if (id === null) return;
      if (event.update.sessionUpdate === "tool_call") {
        // A resumed worker may announce a live command again.
        if (!starts.get(session)?.has(id)) entry(starts, session).set(id, now);
      }
      else if (event.update["status"] === "completed" || event.update["status"] === "failed")
        starts.get(session)?.delete(id);
      return;
    }
    // A command that needs an approval starts with the answer.
    case "permission_request": {
      const id = toolCallIdOf(event.tool_call);
      if (id === null) return;
      starts.get(session)?.delete(id);
      entry(asked, session).set(event.request_id, id);
      return;
    }
    case "permission_resolved": {
      const id = asked.get(session)?.get(event.request_id);
      if (id !== undefined) entry(starts, session).set(id, now);
      asked.get(session)?.delete(event.request_id);
      return;
    }
    case "turn_end":
      starts.delete(session);
      asked.delete(session);
      return;
    case "lifecycle":
      return;
  }
}

export function commandStartedAt(session: string, id: string): number | undefined {
  return starts.get(session)?.get(id);
}

function endsTurn(event: Envelope): boolean {
  return event.kind === "turn_end" ||
    (event.kind === "lifecycle" && event.status !== "busy") ||
    (event.kind === "update" && event.update.sessionUpdate === "user_message_chunk" &&
      !isSteeringEcho(event.update));
}

/** The newest open command of the current turn. */
export function openCommand(
  items: readonly RenderItem[],
  timeline: readonly Envelope[],
): { id: string } | undefined {
  const item = items.findLast((row) =>
    row.kind === "tool" && row.toolKind === "execute" && row.status === "in_progress" &&
    extractRawShellCommand(row.rawInput) !== null
  );
  if (item?.kind !== "tool") return undefined;
  const seq = Number(item.key);
  for (let index = timeline.length - 1; index >= 0; index--) {
    const event = timeline[index]!;
    if (event.seq <= seq) return { id: item.id };
    if (endsTurn(event)) return undefined;
  }
  return undefined;
}

export function commandActivityLabel(elapsedMs: number | undefined): string {
  if (elapsedMs === undefined) return "Command running";
  const seconds = Math.max(0, Math.floor(elapsedMs / 1_000));
  const minutes = Math.floor(seconds / 60);
  const time = minutes === 0
    ? `${String(seconds)}s`
    : minutes < 60
      ? `${String(minutes)} min`
      : `${String(Math.floor(minutes / 60))} h ${String(minutes % 60)} min`;
  return `Command running · ${time}`;
}
