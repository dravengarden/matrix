import type { Place } from "./freshSignInReturn";
import { AgentToolsSettings, SessionToolsSection } from "./src/AgentToolsPanel";
import AgentsPage from "./src/agents/AgentsPage";
import { useAgents } from "./src/agents/useAgents";
import { ExtensionManager } from "./src/extensions/ExtensionManager";
import { MatrixIntegrationSettings } from "./src/integration/CowboyIntegrationSettings";
import { DocTranslationSettingsContent } from "./src/settings/v4/DocTranslationSettings";

function Agents({ onClose }: { onClose: () => void }) {
  const { agents } = useAgents();
  return agents ? <AgentsPage agents={agents} onClose={onClose} /> : null;
}

/** The same controls that the change was made with. */
export default function ChangePlace({ where: { place, of }, onClose }: { where: Place; onClose: () => void }) {
  switch (place) {
    case "agents":
      return <Agents onClose={onClose} />;
    case "defaults":
      return <AgentToolsSettings />;
    case "extensions":
      return <ExtensionManager initialMachineId={of} />;
    case "skills":
      return <MatrixIntegrationSettings />;
    case "tools":
      return of === undefined ? null : <SessionToolsSection sessionId={of} />;
    case "translation":
      return <DocTranslationSettingsContent />;
  }
}
