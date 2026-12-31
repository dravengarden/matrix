// The page counts a hold as seen once its row stands in the page's state. An
// answer that is dropped on the way tells the person nothing.
import type { Envelope } from "./src/protocol";
import { replicaTailConflicts } from "./src/replicaTail";
import { commitOlderPage, loadOlder } from "./src/store/history";
import { clearBoundaries, replicaTails, rt, transcriptEpoch } from "./src/store/state";
import * as inbound from "./src/store/inbound";

export * from "./src/store/inbound";

type Message = Parameters<typeof inbound.handle>[0];
function shown(message: Message): void {
  if (message.type !== "session_updated") return;
  const tell: unknown = Reflect.get(globalThis, "matrixShown");
  const { id, matrix_hold: hold } = message.session as typeof message.session & { matrix_hold?: unknown };
  if (hold !== undefined && typeof tell === "function") tell(id, hold);
}

export const handle: typeof inbound.handle = (message) => {
  inbound.handle(message);
  shown(message);
};
// Let the ordinary snapshot remove a disconnected replica before first paint.
// If one scrollback page can reach it, restore only the matching prefix. A
// clear, a switch or a conflicting copy must never bring the prefix back.
function joinSaved(message: Extract<Message, { type: "snapshot" }>, saved: readonly Envelope[]): void {
  const id = message.session_id;
  const last = saved.at(-1)?.seq;
  const first = message.events[0]?.seq;
  if (!last || !first || message.reached_start || first <= last || first - last > 128) return;
  const epoch = transcriptEpoch.get(id);
  const current = () => rt.openedSessionId === id && transcriptEpoch.get(id) === epoch;
  requestAnimationFrame(async () => {
    if (!current() || rt.state.pagination.get(id)?.beforeSeq !== first || !await loadOlder(id) || !current()) return;
    const live = rt.state.timelines.get(id);
    const start = live?.[0]?.seq;
    const page = rt.state.pagination.get(id);
    if (!live || !start || !page || page.loadingOlder || page.reachedStart ||
        !saved.some(event => event.seq === start) || replicaTailConflicts(saved, live)) return;
    const clear = clearBoundaries.get(id) ?? 0;
    const prefix = saved.filter(event => event.seq >= clear && event.seq < start);
    const before = prefix[0]?.seq;
    if (before) commitOlderPage(id, { events: prefix, next_before_seq: before, reached_start: false });
  });
}

export const applyBootstrapMessage: typeof inbound.applyBootstrapMessage = (message, ...rest) => {
  // Applying a snapshot retires the replica and advances the pagination epoch.
  const saved = message.type === "snapshot" ? replicaTails.get(message.session_id) : undefined;
  inbound.applyBootstrapMessage(message, ...rest);
  if (message.type === "snapshot" && saved) joinSaved(message, saved);
  shown(message);
};
