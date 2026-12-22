import { SessionSupervisorToggleView } from "./SessionSupervisorToggleView";
import { useSessionSupervisorController } from "./useSessionSupervisorController";

export function SessionSupervisorSettings({
  sessionId,
  desktop = false,
}: {
  sessionId: string;
  desktop?: boolean | undefined;
}): React.JSX.Element | null {
  const { toggleState, saving, error, setEnabled } = useSessionSupervisorController(sessionId, false);
  if (!toggleState) return null;
  return (
    <SessionSupervisorToggleView
      state={toggleState}
      saving={saving}
      error={error}
      desktop={desktop}
      onChange={setEnabled}
    />
  );
}
