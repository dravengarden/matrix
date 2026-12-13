import { useState } from "react";
import type { Agent } from "../api/agents";
import { AgentPicker } from "./AgentPicker";
import { AgentsView } from "./AgentsPage";

export default { title: "Agents/Management" };
const example: Agent = {
  id: "agt_demo",
  revision: 2,
  name: "Engineering",
  runtime: "codex",
  backend: "codex.openai",
  account_id: "acc_team",
  account_label: "Team",
  model: "astra",
  effort: "medium",
  allow_session_override: true,
  usable: true,
  archived: false,
};
const agents = [
  example,
  { ...example, id: "agt_second", name: "Research", account_label: "Research team" },
  {
    ...example,
    id: "agt_other",
    name: "Writing",
    account_label: "Personal",
    usable: false,
    unusable_reason: "Account unavailable",
  },
];
export function Page() {
  const [action, setAction] = useState("");
  return (
    <>
      <AgentsView
        agents={agents}
        unresolved={2}
        canConfigure
        onTask={(task) => setAction(task.kind)}
      />
      <output>{action}</output>
    </>
  );
}
export function Picker() {
  const [value, setValue] = useState(example.id);
  return <AgentPicker agents={agents} value={value} onChange={setValue} />;
}
