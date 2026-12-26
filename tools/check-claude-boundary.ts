// Frozen Claude boundary (specs/changes/chg-zvd8v2-actor-abi-v1, req-ev1a10).
//
// Matrix runs the unmodified official Claude Code client. A runtime migration
// must not change how that client is started, what it is told, where its
// credentials live, how it reaches the network, or what can make it send a
// request. This check compares those sources with
// tools/claude-boundary-baseline.json and fails on any difference. It asks for
// a review; it does not say that the recorded state is the right one.
//
//   bun tools/check-claude-boundary.ts
//   bun tools/check-claude-boundary.ts --update <group> --reason "<why>"
//
// Rust sources are compared by item, without comments, tests or line breaks,
// so unrelated edits to a shared file do not trip it. JSON manifests are
// compared without version stamps and presentation.

import { createHash } from "node:crypto";
import { readdir, readFile, writeFile } from "node:fs/promises";
import { measured, rustCode, stripRustTests } from "./check-structure.ts";

export const BASELINE = "tools/claude-boundary-baseline.json";

type Entries = Record<string, string | number>;
export interface Group {
  /** What the owner accepted, and why, at the last update of this group. */
  reason: string;
  entries: Entries;
}
export interface Baseline {
  schema: 1;
  groups: Record<string, Group>;
}

const sha256 = (text: string) => createHash("sha256").update(text).digest("hex");

/** Rust with comments and tests blanked and white space folded; literals stay. */
export function rustText(source: string): string {
  const lexed = rustCode(source);
  const { code } = stripRustTests(lexed);
  let out = "";
  let i = 0;
  const space = () => {
    if (out !== "" && !out.endsWith(" ")) out += " ";
  };
  while (i < code.length) {
    const c = code[i]!;
    if (/\s/.test(c)) {
      space();
      i++;
      continue;
    }
    if (c === '"') {
      const end = code.indexOf('"', i + 1);
      const stop = end === -1 ? code.length : end + 1;
      out += source.slice(i, stop);
      i = stop;
      continue;
    }
    const char = c === "'" ? /^'\s+'/.exec(code.slice(i, i + 16)) : null;
    if (char) {
      out += source.slice(i, i + char[0].length);
      i += char[0].length;
      continue;
    }
    out += c;
    i++;
  }
  return out.trim();
}

/** Every production definition of a `fn` or `const` with this name. */
export function rustItem(source: string, name: string): string {
  const { code } = stripRustTests(rustCode(source));
  const found: string[] = [];
  for (const match of code.matchAll(new RegExp(`\\b(fn|const)\\s+${name}\\b`, "g"))) {
    let depth = 0;
    let end = -1;
    for (let k = match.index; k < code.length; k++) {
      const c = code[k]!;
      if (c === "(" || c === "[") depth++;
      else if (c === ")" || c === "]") depth--;
      else if (c === "{") depth++;
      else if (c === "}") {
        depth--;
        if (depth === 0 && match[1] === "fn") {
          end = k + 1;
          break;
        }
      } else if (c === ";" && depth === 0) {
        end = k + 1;
        break;
      }
    }
    if (end === -1) throw new Error(`cannot find the end of ${name}`);
    found.push(rustText(source.slice(match.index, end)));
  }
  if (found.length === 0) throw new Error(`no definition of ${name}`);
  return found.join("\n");
}

/** A manifest without release stamps and presentation. */
export function manifestText(source: string): string {
  const drop = new Set(["version", "component_release", "sdk_version", "display", "activity"]);
  const { components, host, runtime, ...rest } = JSON.parse(source);
  const kept = Object.fromEntries(Object.entries(rest).filter(([key]) => !drop.has(key)));
  return JSON.stringify({
    ...kept,
    ...(components && { components: components.map((entry: { id: string }) => entry.id).sort() }),
    ...(host?.account_usage && { account_usage: host.account_usage }),
    // Its dependency versions and integrity digests are the binary pins.
    ...(runtime && { runtime }),
  });
}

/** The pinned worker source in flake.nix and flake.lock. */
export function workerPin(flake: string, lock: string): Entries {
  const url = /cowboy-workers\.url\s*=\s*"([^"]+)"/.exec(flake)?.[1];
  const locked = JSON.parse(lock).nodes["cowboy-workers"]?.locked;
  if (!url || !locked?.rev || !locked.narHash) throw new Error("no pinned worker source");
  return {
    "flake.nix#cowboy-workers.url": url,
    "flake.lock#cowboy-workers": `${locked.rev} ${locked.narHash}`,
  };
}

const PROMPT_SITES: [string, RegExp][] = [
  ["hub dispatch", /(?:\bDispatchReq\s*\{|\.\s*begin_direct_dispatch\s*\()/g],
  ["worker prompt", /\b(?:Agent|Worker)Command\s*::\s*(?:Prompt|TurnPrompt)\b/g],
  ["automatic prompt", /\b(?:submit|admit)_automatic\w*\s*\(/g],
  ["managed prompt", /\bsubmit_(?:managed_prompt|call_notice)\s*\(/g],
  ["peer notice", /\bsubmit_peer_notice\s*\(/g],
  ["scheduled draft", /\bfire_scheduled_draft(?:_at)?\s*\(/g],
  // An actor's effect may start or prompt a session through any path above.
  ["effect handler", /\bimpl\s+EffectHandler\s+for\b/g],
  // A side question has no turn and no queue, but the session sends a request
  // for it. So every place that names one counts, and every call that passes one on.
  ["side question", /\bBtwAsk\b|\.\s*btw\s*\(|\bbtw\s*::\s*handle\s*\(|\bside_question\s*\(/g],
  ["owner prompt", /(?:\bhub\s*\.\s*submit|\bsubmit_(?:context|inner))\s*\(/g],
];

const USAGE_SITES: [string, RegExp][] = [
  ["collector dispatch", /\bbegin_(?:native|portable)_(?:usage|reset|renewal|refresh)\s*\(/g],
  ["collector start", /\blimiter\s*\.\s*start\w*\s*\(/g],
  ["account refresh", /\brefresh_one\s*\(/g],
  ["service refresh", /\bcollect_and_store\s*\(/g],
  ["reset", /\b(?:reserve_reset|consume_reset\w*)\s*\(/g],
];

function siteCounts(code: string, sites: [string, RegExp][]): Record<string, number> {
  const counts: Record<string, number> = {};
  for (const [name, pattern] of sites) {
    const count = [...code.matchAll(pattern)].length;
    if (count > 0) counts[name] = count;
  }
  return counts;
}

/** The default pace of the collector, from the Service configuration schema. */
export function usageDefaults(source: string): Entries {
  const defaults: Entries = {};
  const fields = /key: "(usage\.[a-z_]+)",[\s\S]*?default: ([^\n]+),\n/g;
  for (const [, key, value] of source.matchAll(fields)) defaults[`config ${key}`] = value!;
  if (!defaults["config usage.account_interval"]) throw new Error("no usage defaults");
  return defaults;
}

/** Places that can start a usage collector or spend a reset. */
export function usageSites(source: string): Record<string, number> {
  return siteCounts(stripRustTests(rustCode(source)).code, USAGE_SITES);
}

/** Places in one production Rust file that can put a prompt on its way. */
export function promptSites(source: string): Record<string, number> {
  const { code } = stripRustTests(rustCode(source));
  const counts = siteCounts(code, PROMPT_SITES);
  // The label names who asked for an automatic prompt.
  for (const match of rustText(source).matchAll(/DeliveryOrigin::cowboy\(\s*("[^"]*"|\w+)/g)) {
    const name = `origin ${match[1]}`;
    counts[name] = (counts[name] ?? 0) + 1;
  }
  return counts;
}

const MACHINE = "components/machine/src";
const ACCOUNT_USAGE = "components/server-accounts/src/server/provider_accounts/usage";
const PLUGIN = "plugins/claude-code";

interface Source {
  /** Whole files, compared byte for byte (Rust: without comments and tests). */
  files?: string[];
  /** Whole directories, so a new file is a difference too. */
  directories?: string[];
  /** Single `fn` or `const` items of a shared Rust file. */
  items?: Record<string, string[]>;
  manifests?: string[];
}

export const SOURCES: Record<string, Source> = {
  "worker-launch": {
    files: [`${MACHINE}/machine_broker/worker_environment.rs`],
    items: {
      [`${MACHINE}/machine_broker.rs`]: [
        "spawn_worker",
        "session_context_environment",
        "worker_unit_name",
      ],
      [`${MACHINE}/machine_broker/worker_launch.rs`]: [
        "launch_worker_command",
        "push_worker_args",
        "push_launch_identity_args",
        "push_initial_config_preferences_arg",
        "prepare_launch_environment",
        "launch_session_environment",
        "resolve_launch_provider",
        "retry_portable_launch",
        "append_worker",
      ],
      [`${MACHINE}/machine_broker/mcp_launch.rs`]: ["launch_extensions_environment"],
      [`${MACHINE}/machine_plugins.rs`]: ["launch_context_from_package"],
      [`${MACHINE}/passthrough_policy/equivalence.rs`]: ["compare_passthrough_baseline"],
    },
  },
  plugin: {
    directories: [
      `${PLUGIN}/runtime`,
      `${PLUGIN}/collector`,
      `${PLUGIN}/relay`,
      "third_party/claude-agent-acp",
    ],
    files: [
      `${PLUGIN}/host.json`,
      // Copied into the packaged adapter by runtime/build.ts.
      "components/memory-client/index.mjs",
      "components/provider-runtime/mcp-bindings.mjs",
      "components/provider-runtime/execution-connection.mjs",
      "components/provider-runtime/diagnostics-client.mjs",
      "components/provider-runtime/post-edit-notes.mjs",
    ],
    manifests: [`${PLUGIN}/plugin.json`, `${PLUGIN}/provider.json`],
  },
  // The adapter's own instructions are part of `plugin`.
  "startup-instructions": {
    items: {
      "src/agent_mcp.rs": [
        "INSTRUCTIONS",
        "READ_DESCRIPTION",
        "EXECUTE_DESCRIPTION",
        "RECEIPT_DESCRIPTION",
        "STATUS_DESCRIPTION",
      ],
      "src/agent_mcp/discovery.rs": ["tool_definitions", "list_tools", "initialize"],
    },
  },
  "credential-custody": {
    files: [`${MACHINE}/machine_plugins/custody.rs`],
    items: {
      [`${MACHINE}/machine_plugins/launch_context.rs`]: [
        "launch_account_with_environment",
        "launch_account",
        "apply_credential_directory_environment_locked",
        "credential_directories",
      ],
      [`${MACHINE}/machine_plugins.rs`]: ["native_session"],
      [`${MACHINE}/machine_floor.rs`]: ["custody_denied", "supported_auth"],
    },
  },
  // Which accounts have which protection (chg-n94nxc). A release that changes it goes alone.
  "account-protection": { files: ["components/store/src/account_protection.rs"] },
  egress: {
    files: [
      `${MACHINE}/machine_broker/worker_launch/floor.rs`,
      `${MACHINE}/machine_broker/host_ipv4_only.rs`,
      `${MACHINE}/machine_cli/network_policy.rs`,
    ],
    items: {
      [`${MACHINE}/machine_floor.rs`]: [
        "PROPERTY",
        "UNSET",
        "parse",
        "allows",
        "vendor",
        "required",
        "allows_host_cgroup_confinement",
        "check",
        "classify",
        "network",
        "effective",
      ],
      [`${MACHINE}/machine_floor/process.rs`]: [
        "unit_args",
        "restricted_args",
        "verify_properties",
      ],
    },
  },
};

/** What paces the collector. Where it is started from is counted separately. */
export const USAGE_PACING: Source = {
  items: {
    "src/usage/limiter.rs": [
      "QUICK_RETRIES",
      "QUICK_RETRY_MS",
      "REMOTE_POLL_START_BOUND_MS",
      "new",
      "empty",
      "budget",
      "start",
      "start_bounded",
      "start_action",
      "start_action_counted",
      "start_action_bounded",
      "start_with",
      "finish",
      "drop",
      "save",
    ],
    "src/usage/native.rs": ["due"],
    "src/usage.rs": ["AUTO_REFRESH_INTERVAL", "MANUAL_REFRESH_COOLDOWN"],
    [`${ACCOUNT_USAGE}.rs`]: ["run", "refresh_owned"],
    [`${ACCOUNT_USAGE}/reset.rs`]: ["admit"],
    [`${ACCOUNT_USAGE}/reset/schedule.rs`]: ["TICK", "BATCH", "run", "fire", "claim"],
  },
};

/** Tests, notes and the workspace they run in are not shipped. */
export function shipped(path: string): boolean {
  return !/\.test\.[a-z]+$|\.md$|\/(?:node_modules|target|tests)\//.test(path);
}

async function tree(path: string): Promise<string[]> {
  const out: string[] = [];
  for (const entry of await readdir(path, { withFileTypes: true })) {
    const child = `${path}/${entry.name}`;
    if (entry.isDirectory()) {
      if (shipped(`${child}/`)) out.push(...(await tree(child)));
    } else if (shipped(child)) out.push(child);
  }
  return out;
}

async function collectSource(source: Source): Promise<Entries> {
  const entries: Entries = {};
  const paths = [...(source.files ?? [])];
  for (const directory of source.directories ?? []) paths.push(...(await tree(directory)));
  for (const path of paths) {
    const text = await readFile(path, "utf8");
    entries[path] = sha256(path.endsWith(".rs") ? rustText(text) : text);
  }
  for (const path of source.manifests ?? []) {
    entries[path] = sha256(manifestText(await readFile(path, "utf8")));
  }
  for (const [path, names] of Object.entries(source.items ?? {})) {
    const text = await readFile(path, "utf8");
    for (const name of names) entries[`${path}#${name}`] = sha256(rustItem(text, name));
  }
  return entries;
}

export async function collect(): Promise<Record<string, Entries>> {
  const groups: Record<string, Entries> = {};
  for (const [name, source] of Object.entries(SOURCES)) groups[name] = await collectSource(source);
  groups["worker-source"] = {
    ...workerPin(await readFile("flake.nix", "utf8"), await readFile("flake.lock", "utf8")),
    "worker-generation.txt": (await readFile("worker-generation.txt", "utf8")).trim(),
  };
  const sites: Entries = {};
  const usage = await collectSource(USAGE_PACING);
  for (const path of [...(await tree("src")), ...(await tree("components"))]) {
    if (!path.endsWith(".rs") || !measured(path)) continue;
    // The Machine only routes prompts that the Controller sent.
    if (path.startsWith(`${MACHINE}/`)) continue;
    const text = await readFile(path, "utf8");
    for (const [site, count] of Object.entries(promptSites(text))) {
      sites[`${path}#${site}`] = count;
    }
    for (const [site, count] of Object.entries(usageSites(text))) {
      usage[`${path}#${site}`] = count;
    }
  }
  const config = await readFile("src/config/schema.rs", "utf8");
  for (const [key, value] of Object.entries(usageDefaults(config))) usage[key] = value;
  groups["prompt-sources"] = sites;
  groups["usage-collection"] = usage;
  for (const [name, entries] of Object.entries(groups)) {
    groups[name] = Object.fromEntries(
      Object.entries(entries).sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0)),
    );
  }
  return groups;
}

export function differences(actual: Record<string, Entries>, baseline: Baseline): string[] {
  const out: string[] = [];
  for (const group of new Set([...Object.keys(actual), ...Object.keys(baseline.groups)])) {
    const now = actual[group] ?? {};
    const recorded = baseline.groups[group]?.entries ?? {};
    if (!baseline.groups[group]?.reason?.trim()) out.push(`${group}: no recorded reason`);
    for (const key of new Set([...Object.keys(now), ...Object.keys(recorded)])) {
      if (now[key] === recorded[key]) continue;
      const change =
        recorded[key] === undefined
          ? "new"
          : now[key] === undefined
            ? "gone"
            : typeof now[key] === "number"
              ? `${recorded[key]} -> ${now[key]}`
              : "changed";
      out.push(`${group}: ${key} (${change})`);
    }
  }
  return out;
}

/** Accept one group's current state. Other groups keep what was reviewed. */
export function accept(
  actual: Record<string, Entries>,
  baseline: Baseline,
  group: string,
  reason: string,
): Baseline {
  const entries = actual[group];
  if (!entries) throw new Error(`unknown group ${group}; known: ${Object.keys(actual).join(", ")}`);
  if (reason.trim().length < 12) throw new Error("--reason must say what changed and why");
  return {
    schema: 1,
    groups: { ...baseline.groups, [group]: { reason: reason.trim(), entries } },
  };
}

async function main(argv: string[]): Promise<number> {
  const actual = await collect();
  const baseline = JSON.parse(await readFile(BASELINE, "utf8")) as Baseline;
  const update = argv.indexOf("--update");
  if (update !== -1) {
    const reason = argv.indexOf("--reason");
    const next = accept(
      actual,
      baseline,
      argv[update + 1] ?? "",
      reason === -1 ? "" : (argv[reason + 1] ?? ""),
    );
    await writeFile(BASELINE, `${JSON.stringify(next, null, 2)}\n`);
    return 0;
  }
  const found = differences(actual, baseline);
  if (found.length > 0) {
    console.error(
      `The frozen Claude boundary changed:\n  ${found.join("\n  ")}\n` +
        "If this is not intended, revert it. If it is, say so in the change, have it reviewed, and\n" +
        'record it: bun tools/check-claude-boundary.ts --update <group> --reason "<what and why>"',
    );
    return 1;
  }
  const count = Object.values(actual).reduce((sum, group) => sum + Object.keys(group).length, 0);
  console.log(`Claude boundary: ${count} entries unchanged`);
  return 0;
}

if (import.meta.main) process.exit(await main(process.argv.slice(2)));
