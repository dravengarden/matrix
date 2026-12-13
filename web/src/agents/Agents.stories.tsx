import claude from "../../../plugins/claude-code/provider.json";
import antigravity from "../../../plugins/antigravity/provider.json";
import { managementEntryFixture } from "../providerManagement.fixture";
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

export function SessionPicker() {
  const [value, setValue] = useState("neon");
  const choices = [
    {
      ...example,
      id: "neon",
      name: "antigravity",
      runtime: "antigravity",
      backend: "antigravity.google",
      model: "gemini-4-neon",
      effort: "high",
      account_label: "Husky",
    },
    {
      ...example,
      id: "opus",
      name: "Engineering",
      runtime: "claude-code",
      backend: "claude-code.anthropic",
      model: "opus",
      effort: "max",
      account_label: "Claude · Lark",
      runtime_machine_pin: "ovh",
    },
  ];
  const entries = [antigravity, claude].map((source) => {
    const entry = managementEntryFixture(source.id);
    entry.manifest.display.name = source.display.name;
    const icon = entry.manifest.ui.assets.find((a) => a.id === entry.manifest.display.icon_asset)!;
    icon.content = {
      kind: "vector_path",
      view_box: source.display.mark_view_box,
      path: source.display.mark_path,
      fill: source.display.accent,
    };
    entry.manifest.configuration.presets = source.configuration_presets.map((p) => ({
      ...p,
      is_default: "is_default" in p && p.is_default === true,
      values: Object.fromEntries(Object.entries(p.values)),
    }));
    return entry;
  });
  return (
    <AgentPicker
      value={value}
      onChange={setValue}
      agents={[
        ...choices,
        {
          ...choices[0]!,
          id: "disabled",
          name: "Research",
          usable: false,
          unusable_reason: "account_unavailable",
        },
      ]}
      placement={{
        agentInstallation(provider) {
          const entry = entries.find((e) => e.provider_id === provider);
          return (
            entry && {
              entry,
              machine: { display_name: provider === "claude-code" ? "OVH" : "Hawk" },
            }
          );
        },
        machineName: (id) => id.toUpperCase(),
      }}
    />
  );
}
