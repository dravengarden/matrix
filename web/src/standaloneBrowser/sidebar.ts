// The Sessions-tree projection of the owner's browsers (chg-9c8gx3).
import { indexDestination } from "./destination";
import { workspaceId } from "./route";
import type { SidebarBrowser } from "../sessionTree";
import type { BrowserListState } from "./store";

const RUNNING = new Set(["starting", "detached", "attached"]);

export function sidebarBrowsers(state: BrowserListState): readonly SidebarBrowser[] {
  if (state.status !== "ready") return [];
  if (state.index)
    return state.index.map((row) => ({
      browser_id: workspaceId(row),
      label:
        row.origin === "general"
          ? row.label
          : `${row.origin === "shared" ? "Shared" : "Account"} · ${row.label}`,
      machine_id: indexDestination(row),
      folder_id: row.folder_id ?? null,
      deleting: row.deleting,
      running: row.state !== null && RUNNING.has(row.state),
    }));
  return state.list.browsers.map((row) => ({
    browser_id: row.browser_id,
    label: row.label,
    machine_id: row.machine_id,
    folder_id: row.folder_id,
    deleting: row.deleting,
    running: row.state !== null && RUNNING.has(row.state.state),
  }));
}
