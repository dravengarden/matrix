import { joinedSession } from "../joinedSession";
import { useCallback, useRef } from "react";
import type { RenderItem } from "../derive";
import type { PinnedDocHost } from "./hostContext";
import { documentNotice } from "../documents/DocumentNotifications";
import { desktopCompositionActive } from "../desktop/commands/keyIntent";

export function usePinMessageAction(
  host: PinnedDocHost | null,
  item: Extract<RenderItem, { kind: "message" }>,
  disabled: boolean,
  sessionId: string,
) {
  const busy = useRef(false);
  const messageId =
    item.role === "assistant" &&
    item.chunks.some((chunk) => chunk.type === "text" && chunk.text.trim())
      ? joinedSession(sessionId)
        ? `reply-${item.key}-${item.lastSeq}`
        : item.messageId
      : undefined;
  const pin = useCallback(() => {
    if (!host || !messageId || disabled || busy.current || desktopCompositionActive()) return;
    busy.current = true;
    void host
      .pinMessage(messageId, `reply:${sessionId}:${item.key}`)
      .catch((error: Error) => documentNotice(error.message))
      .finally(() => {
        busy.current = false;
      });
  }, [host, messageId, disabled, sessionId, item.key]);
  return !disabled && messageId && host ? pin : undefined;
}
