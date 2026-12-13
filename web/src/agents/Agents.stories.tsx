import claude from "../../../plugins/claude-code/provider.json";
import antigravity from "../../../plugins/antigravity/provider.json";
import { managementEntryFixture } from "../providerManagement.fixture";
import { useState } from "react";
import type { Agent } from "../api/agents";
import { AgentPicker, RunsOn } from "./AgentPicker";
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
  { ...example, id: "agt_high", variant_of: example.id, name: "Engineering High", effort: "high" },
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
  const [machine, setMachine] = useState("hawk");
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
      name: "claude-code",
      runtime: "claude-code",
      backend: "claude-code.anthropic",
      model: "opus",
      effort: "default",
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
  const selected = choices.find((a) => a.id === value)!;
  const placement = {
    installations: [
      { provider: "antigravity", runtime_machine_id: "hawk", value: "hawk" },
      { provider: "antigravity", runtime_machine_id: "ovh", value: "ovh" },
      { provider: "claude-code", runtime_machine_id: "ovh", value: "claude" },
    ],
    installation: { value: machine },
    selectInstallation: setMachine,
    agentInstallation(provider: string) {
      const entry = entries.find((e) => e.provider_id === provider);
      return (
        entry && {
          entry,
          machine: {
            display_name: provider === "claude-code" || machine === "ovh" ? "OVH" : "Hawk",
          },
        }
      );
    },
    machineName: (id: string) => (id === "ovh" ? "OVH" : "Hawk"),
  };
  return (
    <div style={{ display: "grid", gap: 12, maxWidth: 440 }}>
      <AgentPicker
        value={value}
        onChange={setValue}
        placement={placement}
        agents={[
          ...choices,
          {
            ...choices[1]!,
            id: "max",
            name: "claude-code-opus-max",
            effort: "max",
            variant_of: "opus",
          },
          {
            ...choices[0]!,
            id: "disabled",
            name: "Research",
            usable: false,
            unusable_reason: "account_unavailable",
          },
        ]}
      />
      <RunsOn agent={selected} placement={placement} />
    </div>
  );
}

/** An Agent on a paid API-key Account: owner-started only until allowed. */
export function OwnerStartedOnly() {
  return (
    <AgentsView
      agents={[
        {
          ...example,
          id: "agt_paid",
          account_label: "OpenAI API · Personal",
          agent_initiated: false,
        },
      ]}
      unresolved={0}
      canConfigure
      onTask={() => {}}
    />
  );
}
