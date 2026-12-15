import type { BrowserRead } from "../machineBrowser/api";
import type { BrowserIndexRow } from "./api";

export type MachineNames = readonly { id: string; display_name?: string | undefined }[];

export function machineName(id: string, machines: MachineNames = []): string {
  const name = machines.find((m) => m.id === id)?.display_name?.trim();
  return name && name !== id ? name : id.toUpperCase();
}

export function destinationLabel(machine: string, guarded: boolean): string {
  return guarded ? `${machine} · Claude and Anthropic sites are blocked here.` : machine;
}

export function pinnedLabel(machine: string | null | undefined, names: MachineNames = []): string {
  return machine ? `${machineName(machine, names)} only` : "Restricted to pinned Machines";
}

export function indexDestination(row: BrowserIndexRow, names: MachineNames = []): string {
  if (row.pinned && row.pinned_machine) {
    const guarded =
      row.pinned_guarded ||
      row.machines.some((m) => m.machine_id === row.pinned_machine && m.guarded);
    return destinationLabel(pinnedLabel(row.pinned_machine, names), guarded);
  }
  const machines = row.machines
    .map((m) => destinationLabel(machineName(m.machine_id, names), m.guarded))
    .join(", ");
  if (!row.pinned) return machines || "Not started";
  return [pinnedLabel(null), machines].filter(Boolean).join(" · ");
}

export function panelDestination(read: BrowserRead | undefined, machines: MachineNames): string {
  const guarded = (id: string) => read?.guarded_machines?.includes(id) ?? false;
  if (read?.pinned && read.pinned_machine)
    return destinationLabel(
      pinnedLabel(read.pinned_machine, machines),
      guarded(read.pinned_machine),
    );
  const current = read?.machine_id ?? read?.placements[0]?.machine_id;
  const label = (id: string) => destinationLabel(machineName(id, machines), guarded(id));
  if (!read?.pinned) return current ? label(current) : "Not started";
  const ids = read.machine_id
    ? [read.machine_id]
    : (read.placements.length ? read.placements : (read.capable_machines ?? [])).map(
        (m) => m.machine_id,
      );
  return [pinnedLabel(null), ...ids.map(label)].join(" · ");
}
