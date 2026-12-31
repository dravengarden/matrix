// The page counts a hold as seen once its row stands in the page's state. An
// answer that is dropped on the way tells the person nothing.
import { loadOlder } from "./src/store/history";
import { replicaTails, rt, transcriptEpoch } from "./src/store/state";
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
// If one scrollback page can reach it, load that page. Never restore the saved
// prefix itself: a trimmed copy can have holes, and scrolling back from its
// first entry would skip them without a sign.
function joinSaved(message: Extract<Message, { type: "snapshot" }>, last: number | undefined): void {
  const id = message.session_id;
  const first = message.events[0]?.seq;
  if (!last || !first || message.reached_start || first <= last || first - last > 128) return;
  const epoch = transcriptEpoch.get(id);
  requestAnimationFrame(() => {
    if (rt.openedSessionId === id && transcriptEpoch.get(id) === epoch && rt.state.pagination.get(id)?.beforeSeq === first)
      void loadOlder(id);
  });
}

export const applyBootstrapMessage: typeof inbound.applyBootstrapMessage = (message, ...rest) => {
  // Applying a snapshot retires the replica and advances the pagination epoch.
  const saved = message.type === "snapshot" ? replicaTails.get(message.session_id)?.at(-1)?.seq : undefined;
  inbound.applyBootstrapMessage(message, ...rest);
  if (message.type === "snapshot" && saved) joinSaved(message, saved);
  shown(message);
};
