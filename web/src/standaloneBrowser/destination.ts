import type { BrowserRead } from "../machineBrowser/api";
import type { BrowserIndexRow } from "./api";

export function destinationLabel(machine: string, guarded: boolean): string {
  return guarded ? `${machine} · Claude and Anthropic sites are blocked here.` : machine;
}

export function pinnedLabel(machine: string | null | undefined): string {
  return machine ? `${machine.toUpperCase()} only` : "Restricted to pinned Machines";
}

export function indexDestination(row: BrowserIndexRow): string {
  if (row.pinned && row.pinned_machine) {
    const guarded =
      row.pinned_guarded ||
      row.machines.some((m) => m.machine_id === row.pinned_machine && m.guarded);
    return destinationLabel(pinnedLabel(row.pinned_machine), guarded);
  }
  const machines = row.machines.map((m) => destinationLabel(m.machine_id, m.guarded)).join(", ");
  if (!row.pinned) return machines || "No Machine yet";
  return [pinnedLabel(null), machines].filter(Boolean).join(" · ");
}

export function panelDestination(
  read: BrowserRead | undefined,
  machines: readonly { id: string; display_name?: string | undefined }[],
): string {
  const guarded = (id: string) => read?.guarded_machines?.includes(id) ?? false;
  if (read?.pinned && read.pinned_machine)
    return destinationLabel(pinnedLabel(read.pinned_machine), guarded(read.pinned_machine));
  const current = read?.machine_id ?? read?.placements[0]?.machine_id;
  const label = (id: string) =>
    destinationLabel(machines.find((m) => m.id === id)?.display_name || id, guarded(id));
  if (!read?.pinned) return current ? label(current) : "no Machine yet";
  const ids = read.machine_id
    ? [read.machine_id]
    : (read.placements.length ? read.placements : (read.capable_machines ?? [])).map(
        (m) => m.machine_id,
      );
  return [pinnedLabel(null), ...ids.map(label)].join(" · ");
}
