import { command, signedOut } from "./access.ts";
import type { History } from "./worker.ts";

const titles = new Map<string, string>();

export function title(session: string): string {
  return titles.get(session) ?? session;
}

export function rememberTitle(record: History): void {
  const first = record.items[0]?.text.trim().replace(/\s+/gu, " ") ?? "";
  const chars = Array.from(first);
  titles.set(record.summary.session, first === "" ? record.summary.session :
    chars.slice(0, 60).join("") + (chars.length > 60 ? "…" : ""));
}

// Summaries have no prompt. Read at most one additional history per poll,
// once per visible session in this page, and never persist the transcript.
let reading = false;
export async function nextTitle(ids: readonly string[], selected: string, update: () => void): Promise<void> {
  if (reading || signedOut()) return;
  const session = ids.find((id) => id !== selected && !titles.has(id));
  if (session === undefined) return;
  reading = true;
  titles.set(session, session);
  try {
    const record = await command({ tag: "history", session });
    if (record.tag === "record" && !signedOut()) {
      rememberTitle(record);
      update();
    }
  } catch {
    // The ID remains available even if this history is unavailable.
  } finally {
    reading = false;
  }
}
