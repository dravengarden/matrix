import { sidebarUnavailableNotice } from "../sidebarUnavailable";
import { useStoreSelector } from "../store";

export function useSidebarUnavailable(): ReturnType<typeof sidebarUnavailableNotice> {
  return sidebarUnavailableNotice(useStoreSelector((state) => state.sidebarUnavailable));
}
