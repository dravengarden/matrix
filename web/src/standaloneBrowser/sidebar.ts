import type { SidebarBrowser } from "../sessionTree";
import { workspaceId } from "./route";
import { browserReads, type BrowserListState } from "./store";

const RUNNING = new Set(["starting", "detached", "attached"]);

export function sidebarBrowsers(state: BrowserListState): readonly SidebarBrowser[] {
  if (state.status !== "ready") return [];
  const rows = state.index ?? browserReads(state.list, undefined, state).index ?? [];
  return rows.map((row) => ({
    ...row,
    browser_id: workspaceId(row),
    folder_id: row.origin === "general" ? (row.folder_id ?? null) : null,
    running: !row.deleting && row.state !== null && RUNNING.has(row.state),
  }));
}

export function browserGroups(rows: readonly SidebarBrowser[]) {
  const running: SidebarBrowser[] = [];
  const idle: SidebarBrowser[] = [];
  const other: SidebarBrowser[] = [];
  for (const row of rows) {
    if (row.running) running.push(row);
    else if (row.origin === "account" && !row.machines.length) other.push(row);
    else idle.push(row);
  }
  return { primary: [...running, ...idle], other, running: running.length };
}
