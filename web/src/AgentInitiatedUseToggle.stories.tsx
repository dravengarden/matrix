import { useState } from "react";
import { AgentInitiatedUseToggle } from "./AgentInitiatedUseToggle";
import type { AgentInitiatedUse } from "./subscriptionAccounts";

export default { title: "Settings/Accounts/Agent-initiated use" };

export function Switch() {
  const [value, setValue] = useState<AgentInitiatedUse>("deny");
  return (
    <AgentInitiatedUseToggle
      accountLabel="OpenAI API · Personal"
      value={value}
      disabled={false}
      onChange={setValue}
    />
  );
}

export function Saving() {
  return (
    <AgentInitiatedUseToggle
      accountLabel="Anthropic API · Personal"
      value="allow"
      disabled
      onChange={() => {}}
    />
  );
}
