import type { MachinePresence } from "./protocol";

export type { MachinePresence } from "./protocol";

/** The laptop goes away whenever its lid closes and comes back by itself.
 * Every other Machine that is away needs a look. */
const LAPTOP = "portable";

export function machineAway(machine: { id: string }): "Asleep" | "Offline" {
  return machine.id === LAPTOP ? "Asleep" : "Offline";
}

export function machinePresencePresentation(status: MachinePresence, id = ""): {
  indicator: "running" | "starting" | "exited";
  label: string;
} {
  if (status === "online") return { indicator: "running", label: "online" };
  if (status === "reconnecting") {
    return { indicator: "starting", label: "Reconnecting" };
  }
  return { indicator: "exited", label: status === "offline" ? machineAway({ id }).toLowerCase() : status };
}
