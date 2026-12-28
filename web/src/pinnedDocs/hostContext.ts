import { createContext, useContext } from "react";
import type { WorkspaceOpenRef } from "../widgets/widgetDocument";
import type { ReadingMode } from "../desktop/docReview/annotations";

export interface PinnedDocHost {
  open: (ref: WorkspaceOpenRef, mode?: ReadingMode) => void;
  pinMessage: (messageId: string, legacyPath?: string) => Promise<void>;
}
export const PinnedDocHostContext = createContext<PinnedDocHost | null>(null);
export function usePinnedDocHost() {
  return useContext(PinnedDocHostContext);
}
