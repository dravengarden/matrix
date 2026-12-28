import { heldReason } from "../service/serviceFunctions";
import type { SupervisorToggleState } from "./format";
import { SessionSupervisorToggleView } from "./SessionSupervisorToggleView";
import { useSessionSupervisorController } from "./useSessionSupervisorController";

/** A service without the function watches no session. */
const NONE: SupervisorToggleState = {
  globalEnabled: false,
  enabled: false,
  eligible: false,
  status: "off",
  packAvailable: false,
};

export function SessionSupervisorSettings({
  sessionId,
  desktop = false,
}: {
  sessionId: string;
  desktop?: boolean | undefined;
}): React.JSX.Element | null {
  const { toggleState, saving, error, setEnabled } = useSessionSupervisorController(sessionId, false);
  const state = heldReason("session.tools", sessionId) ? NONE : toggleState;
  if (!state) return null;
  return (
    <SessionSupervisorToggleView
      state={state}
      saving={saving}
      error={error}
      desktop={desktop}
      onChange={setEnabled}
    />
  );
}
