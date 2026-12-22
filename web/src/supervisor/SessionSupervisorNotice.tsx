import { SessionSupervisorNoticeView } from "./SessionSupervisorNoticeView";
import { useSessionSupervisorController } from "./useSessionSupervisorController";

export function SessionSupervisorNotice({
  sessionId,
  desktop = false,
}: {
  sessionId: string;
  desktop?: boolean | undefined;
}): React.JSX.Element | null {
  const { toggleState, notice } = useSessionSupervisorController(sessionId, true);
  if (!toggleState?.enabled || !toggleState.globalEnabled || !notice) return null;
  return <SessionSupervisorNoticeView notice={notice} desktop={desktop} />;
}
