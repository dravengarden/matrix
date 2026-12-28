import { useMemo, type ReactNode } from "react";
import { DocRefHost } from "./DocRefContextProvider";
import { usePinnedStageRoutes } from "../desktop/tiling/usePinnedStageRoutes";

export function DesktopDocRefHost({
  sessionId,
  children,
}: {
  sessionId: string;
  children: ReactNode;
}) {
  const routes = usePinnedStageRoutes(sessionId);
  const host = useMemo(() => routes, [routes.open, routes.openLink, routes.pinMessage]);
  return <DocRefHost host={host}>{children}</DocRefHost>;
}
