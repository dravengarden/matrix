import { Divider } from "@mui/material";
import { SessionToolsSection } from "../AgentToolsPanel";
import { isManagedChild } from "../managedCalls";
import type { SessionMeta } from "../protocol";
import { ServiceGate } from "../service/ServiceGate";
import { SessionContextSettings } from "../SessionContextSettings";
import { SessionSupervisorSettings } from "../supervisor/SessionSupervisorSettings";

/** How the session works beside its agent configuration: linked context,
 *  Supervisor opt-in, Tools. A managed child
 *  is configured by its caller and shows none of them. */
export function SessionBehaviorSections({
  session,
}: {
  session: SessionMeta;
}): React.JSX.Element | null {
  if (isManagedChild(session)) return null;
  return (
    <>
      {/* Right under the Agent block: model and reasoning apply in place;
          another subscription or Provider is a Switch with Back. */}
      <ServiceGate fn="session.fork" session={session.id} offers={session} block>
        <SessionContextSettings session={session} />
      </ServiceGate>
      <Divider />
      <ServiceGate fn="session.tools" session={session.id} block>
        <SessionSupervisorSettings sessionId={session.id} />
      </ServiceGate>
      <Divider />
      <ServiceGate fn="session.tools" session={session.id} block>
        <SessionToolsSection sessionId={session.id} />
      </ServiceGate>
    </>
  );
}
