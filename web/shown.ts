// The page counts a hold as seen once its row stands in the page's state. An
// answer that is dropped on the way tells the person nothing.
import * as inbound from "./src/store/inbound";
import { transcriptShown } from "./shownLedger";

export * from "./src/store/inbound";

type Message = Parameters<typeof inbound.handle>[0];
function shown(message: Message): void {
  if (message.type === "snapshot") {
    transcriptShown(message.session_id, (message as { matrix_ledger?: unknown }).matrix_ledger);
  } else if (message.type === "session_updated") {
    const tell: unknown = Reflect.get(globalThis, "matrixShown");
    const { id, matrix_hold: hold } = message.session as typeof message.session & { matrix_hold?: unknown };
    if (hold !== undefined && typeof tell === "function") tell(id, hold);
  }
}

export const handle: typeof inbound.handle = (message) => {
  inbound.handle(message);
  shown(message);
};
export const applyBootstrapMessage: typeof inbound.applyBootstrapMessage = (message, ...rest) => {
  inbound.applyBootstrapMessage(message, ...rest);
  shown(message);
};
