import { useStoreSelector } from "../store";

export function useExtensionMachines() {
  return useStoreSelector((snapshot) => snapshot.machines).filter(m => m.extension_target !== false);
}
