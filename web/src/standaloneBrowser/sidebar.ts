// The Sessions-tree projection of the owner's standalone browsers (chg-9c8gx3).
import type { SidebarBrowser } from "../sessionTree";
import type { BrowserListState } from "./store";

const RUNNING = new Set(["starting", "detached", "attached"]);

export function sidebarBrowsers(state: BrowserListState): readonly SidebarBrowser[] {
  if (state.status !== "ready") return [];
  return state.list.browsers.map((row) => ({
    browser_id: row.browser_id,
    label: row.label,
    machine_id: row.machine_id,
    folder_id: row.folder_id,
    deleting: row.deleting,
    running: row.state !== null && RUNNING.has(row.state.state),
  }));
}
