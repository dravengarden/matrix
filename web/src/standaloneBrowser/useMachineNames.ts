import { useStoreSelector } from "../store";
import type { MachineNames } from "./destination";

// Occupancy and connection changes do not affect destination labels.
function sameNames(a: MachineNames, b: MachineNames) {
  return (
    a === b ||
    (a.length === b.length &&
      a.every((m, i) => m.id === b[i]?.id && m.display_name === b[i]?.display_name))
  );
}

export function useMachineNames(): MachineNames {
  return useStoreSelector((snapshot) => snapshot.machines, sameNames);
}
