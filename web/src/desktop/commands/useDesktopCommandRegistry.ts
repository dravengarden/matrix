import { presentUiResponse } from "@cowboy/app-shell";
import type React from "react";
import { useCallback, useMemo, useRef } from "react";
import { isMac } from "../../platform";
import { heldCommand } from "../../service/heldCommand";
import type { useDesktopWorkspace } from "../DesktopWorkspaceController";
import { normalizeApprovalCommand } from "./approvalLeaderKeys";
import { assertChromeShortcutAllowed } from "./chromeShortcutPolicy";
import {
  createCommandRegistryStore,
  type DesktopCommandInternalContextValue,
} from "./commandRegistryStore";
import { type DesktopCommand, desktopCommandInScope } from "./desktopCommandHelpers";
import { assertMacShortcutAllowed } from "./macShortcutPolicy";
import { desktopLeaderKey } from "./workspaceShortcuts";
import { assertShortcutRegistrationAllowed } from "./shortcutRegistrationPolicy";

export function useDesktopCommandRegistry(
  workspaceRef: React.MutableRefObject<ReturnType<typeof useDesktopWorkspace>>,
) {
  const storeRef = useRef<ReturnType<typeof createCommandRegistryStore<DesktopCommand>> | null>(
    null,
  );
  if (storeRef.current === null) storeRef.current = createCommandRegistryStore<DesktopCommand>();
  const store = storeRef.current;
  const commands = useRef(store.map);
  const register = useCallback(
    (input: DesktopCommand): (() => void) => {
      const command = normalizeApprovalCommand(heldCommand(input), store.map.values());
      if (
        (command.group === "Approval" || command.id.startsWith("approval.")) &&
        /^[0-9]$/.test(desktopLeaderKey(command) ?? "")
      ) {
        throw new Error("Approval commands must use the Answer group, never tab digits");
      }
      assertMacShortcutAllowed(command.id, command.shortcut);
      assertChromeShortcutAllowed(command.id, command.shortcut, isMac);
      const prefixStroke = command.sequence?.[0];
      if (prefixStroke) {
        assertMacShortcutAllowed("workspace.prefix", prefixStroke);
        assertChromeShortcutAllowed("workspace.prefix", prefixStroke, isMac);
      }
      assertShortcutRegistrationAllowed(command, store.map.values());
      store.map.set(command.id, command);
      store.notify();
      return () => {
        if (store.map.get(command.id) === command) {
          store.map.delete(command.id);
          store.notify();
        }
      };
    },
    [store],
  );
  const execute = useCallback(
    (id: string, { anyScope = false }: { anyScope?: boolean } = {}): boolean => {
      const command = store.map.get(id);
      if (!command || command.when?.() === false) return false;
      if (
        !anyScope &&
        !desktopCommandInScope(
          command,
          workspaceRef.current.focusedPane,
          workspaceRef.current.focusedRegion,
        )
      ) {
        return false;
      }
      command.run();
      presentUiResponse("action");
      return true;
    },
    [store],
  );
  const value = useMemo<DesktopCommandInternalContextValue>(
    () => ({
      register,
      execute,
      list: store.list,
      subscribe: store.subscribe,
      getSnapshot: store.getSnapshot,
    }),
    [execute, register, store],
  );
  return { commands, value };
}
