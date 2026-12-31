/** The original form omits its title from the POST and renames on success. */
export function creationTitle(): string | undefined {
  const fields = document.querySelectorAll<HTMLInputElement>(
    '#create-variant-panel input[placeholder="Name this session"]',
  );
  return fields.length === 1 ? fields[0]?.value.trim() : undefined;
}

/** An open creation form keeps the operation of its tab. */
export const creationOpen = (): boolean => document.querySelector("#create-variant-panel") !== null;

// Session menus are portals. Guard the legacy entries which have no
// capability field. The original shortcut dispatcher also checks aria-disabled.
export function watchSessionMenus(offers: () => Record<string, unknown> | undefined, reason: string): void {
  const held = new Set<HTMLElement>();
  function check(menu: Element): void {
    const flags = offers();
    if (flags == null || (menu.querySelector("[data-session-new-from], [data-session-shortcut]")) == null &&
        !menu.textContent.includes("Mute notifications") && !menu.textContent.includes("Unmute notifications")) return;
    for (const item of menu.querySelectorAll<HTMLElement>('[role="menuitem"]')) {
      const label = item.textContent.trim();
      const flag = item.hasAttribute("data-session-new-from")
        ? "fork" :
        /^(Mute|Unmute) notifications/.test(label) ? "mute" :
        item.dataset["sessionShortcut"] === "r" || label === "Rename" ? "rename" :
        label === "Info" ? "info" : undefined;
      if (flag == null || flags[flag] === true || (flag === "fork" && flags["session_replace"] === true)) continue;
      if (item.inert || item.hasAttribute("aria-disabled")) continue;
      item.inert = true;
      item.setAttribute("aria-disabled", "true");
      item.setAttribute("aria-description", reason);
      held.add(item);
    }
  }
  // Only watch portals entering or leaving the body. Transcript updates
  // and editor mutations don't reach this observer.
  const observer = new MutationObserver((changes) => {
    for (const item of held) if (!item.isConnected) held.delete(item);
    for (const change of changes) for (const node of change.addedNodes) {
      if (node instanceof Element) for (const menu of node.querySelectorAll('[role="menu"]')) check(menu);
    }
  });
  observer.observe(document.body, { childList: true });
  document.addEventListener("click", event => {
    if (event.composedPath().some(node => node instanceof HTMLElement && held.has(node))) {
      event.preventDefault();
      event.stopImmediatePropagation();
    }
  }, true);
}
