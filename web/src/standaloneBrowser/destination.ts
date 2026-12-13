import type { BrowserIndexRow } from "./api";

export function destinationLabel(machine: string, guarded: boolean): string {
  return guarded ? `${machine} · Claude and Anthropic sites are blocked here.` : machine;
}

export function pinnedLabel(machine: string | null | undefined): string {
  return machine ? `${machine.toUpperCase()} only` : "Restricted to pinned Machines";
}

export function indexDestination(row: BrowserIndexRow): string {
  if (row.pinned) return pinnedLabel(row.pinned_machine);
  return (
    row.machines.map((m) => destinationLabel(m.machine_id, m.guarded)).join(", ") ||
    "No Machine yet"
  );
}
