import { getActiveSessionId } from "../controlPlane";
import type { DesktopCommand } from "../desktop/commands/desktopCommandHelpers";
import { commandCanBeHeld, commandHeld } from "./serviceFunctions";
import { sessionMeta } from "./sessionOffers";

/** Every shortcut, leader path and palette entry runs through the registry,
 * so one wrapper there covers them all. Read at use: the session and what
 * the service offers for it change while a command stays registered. */
export function heldCommand(command: DesktopCommand): DesktopCommand {
  if (!commandCanBeHeld(command.id)) return command;
  const held = (): string | undefined => {
    const id = getActiveSessionId();
    return commandHeld(command.id, id, id === null ? undefined : sessionMeta(id));
  };
  return {
    ...command,
    when: () => held() === undefined && command.when?.() !== false,
    get disabledReason() {
      return held() ?? command.disabledReason;
    },
    // The key stays taken, so it cannot fall through to another action.
    get consumeWhenDisabled() {
      return held() !== undefined || command.consumeWhenDisabled === true;
    },
  } as DesktopCommand;
}
