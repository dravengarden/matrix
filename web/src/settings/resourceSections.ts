export const resources = [
  {
    id: "agent",
    index: 3,
    label: "Agents",
    kinds: ["agent", "route"],
    description: "Defaults, revisions, Replace Agent and Routes",
  },
  {
    id: "providers",
    index: 4,
    label: "Accounts",
    kinds: ["account", "identity", "entitlement"],
    description: "Identity groups, credentials and entitlements",
  },
  {
    id: "integration",
    index: 10,
    label: "Skills & MCP",
    kinds: ["skill", "mcp_server", "policy_profile"],
    description: "Skills, MCP servers, policy profiles and Agent bindings",
  },
  {
    id: "machines",
    index: 5,
    label: "Machines & Placement",
    kinds: ["machine", "workspace"],
    description: "Availability, workspaces and restrictions",
  },
  {
    id: "usage",
    index: 6,
    label: "Usage",
    kinds: ["account", "agent"],
    description: "Account and Agent metrics, quota pools and status bar",
  },
  {
    id: "automations",
    index: 11,
    label: "Automations",
    kinds: ["automation"],
    description: "Definitions, revisions and approval state",
  },
] as const;

export function resourceRows(section: number) {
  const destination = resources.find((r) => r.index === section);
  return (
    destination?.kinds.map((kind, index) => ({
      kind,
      shortcut: "xyz"[index]!,
      text:
        kind.replaceAll("_", " ") +
        (kind === "automation" ? " definitions revisions approval state" : ""),
    })) ?? []
  );
}
