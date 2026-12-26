import {
  decodeAnswer,
  Refusal,
  type T_About,
  type T_Answer,
  type T_Command,
  type T_Source,
} from "./contract.generated.ts";

const retired = new Set(["anthropic", "deepseek", "openai", "xai"]);

function choices(input: T_About) {
  const groups = new Map(input.groups.map((group) => [group.id, group]));
  const plugins = input.bindings
    .filter((row) => !retired.has(row.account))
    .sort((a, b) => (a.order ?? 65535) - (b.order ?? 65535))
    .map((row) => ({ id: row.account, name: row.product ?? row.account }));
  const accounts = input.accounts.map((row) => {
    const group = groups.get(row.id);
    return {
      id: row.id,
      name: row.label,
      identity_id: group?.primary_identity_id ?? group?.identity_id ?? null,
    };
  });
  return {
    usage_order: [...plugins, ...accounts],
    machine_order: input.machines.map((m) => ({ id: m.id, name: m.display_name })),
  };
}

// JS trim treats BOM as whitespace and leaves U+0085. Rust uses White_Space.
function order(a: T_Source, b: T_Source): number {
  const x = new TextEncoder().encode(a.id);
  const y = new TextEncoder().encode(b.id);
  for (const [i, byte] of x.entries()) {
    const other = y[i];
    if (other === undefined) return 1;
    if (byte !== other) return byte - other;
  }
  return x.length - y.length;
}

function provider({ id, name, independent }: T_Source) {
  const builtin = id === "codex" ? 240 : id === "claude-code" || id === "antigravity" ? 60 : null;
  const recommended =
    id === "claude-deepseek" || id === "codex-deepseek" || id === "deepseek-harness"
      ? 360
      : builtin;
  return {
    id,
    name,
    builtin_idle_minutes: builtin,
    recommended_idle_minutes: recommended,
    policy_restricted: false,
    restriction: null,
    keepalive_independent: independent,
  };
}

export function view(command: T_Command): T_Answer | Refusal {
  const input = command.facts[0];
  if (input === undefined) return new Refusal();
  switch (input.tag) {
    case "about":
      return decodeAnswer({ tag: input.tag, choices: choices(input) });
    case "rollover": {
      const entries = new Map(
        input.entries
          .filter((entry) => /[^\p{White_Space}]/u.test(entry.id))
          .map((entry) => [entry.id, entry]),
      );
      return decodeAnswer({
        tag: input.tag,
        providers: [...entries.values()].sort(order).map(provider),
      });
    }
  }
}
