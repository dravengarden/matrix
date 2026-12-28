import { createContext, useContext } from "react";
import type { WorkspaceOpenRef } from "../widgets/widgetDocument";
import type { ReadingMode } from "../desktop/docReview/annotations";

export interface PinnedDocHost {
  /** Opens a file an answer links to. False: not a file, or not here. */
  openLink?: (href: string) => boolean;
  open: (ref: WorkspaceOpenRef, mode?: ReadingMode) => void;
  pinMessage: (messageId: string, legacyPath?: string) => Promise<void>;
}
export const PinnedDocHostContext = createContext<PinnedDocHost | null>(null);
export function usePinnedDocHost() {
  return useContext(PinnedDocHostContext);
}
