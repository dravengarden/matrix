import { useEffect } from "react";
import { useDesktopCommandActions } from "./commands/DesktopCommandProvider";
import { desktopLeaderSequence } from "./commands/workspaceShortcuts";
import { sessionMeta } from "../service/sessionOffers";
import { setPaused } from "../store";

/** The keys of the queue in a session of the new Matrix. */
export function JoinedQueueCommands({ session }: { session: string }): null {
  const { register } = useDesktopCommandActions();
  useEffect(() => {
    const clear = () => document.querySelector<HTMLButtonElement>('[data-queue-action="clear"]:not(:disabled):not([aria-disabled])');
    const cleanup = [
      register({
        id: "prompt.pauseQueue",
        title: "Pause or resume drain",
        group: "Prompt",
        sequence: desktopLeaderSequence("TP"),
        leaderAnywhere: true,
        run: () => setPaused(session, sessionMeta(session)?.paused !== true),
      }),
      register({
        id: "pending.queued.clear-all",
        title: "Clear queue",
        group: "Pending messages",
        contexts: ["prompt"],
        sequence: desktopLeaderSequence("TC"),
        when: () => clear() !== null,
        run: () => clear()?.click(),
      }),
    ];
    return () => cleanup.forEach((remove) => remove());
  }, [register, session]);
  return null;
}
