// The table of protected accounts stays the only list of its kind (chg-n94nxc).
//
//   bun tools/check-account-protection.ts
//   bun tools/check-account-protection.ts --update <file> --reason "<why>"
//
// 1. Every Provider of the repository has a row in the table.
// 2. The other lists of the same vendor's names, which answer other questions,
//    have exactly the names recorded here, each with the reason for it.
// 3. Rust that sets policy, and Packs, get no new place that names the Provider of
//    the official client or asks an older list, except where
//    tools/account-names.json says why.

import { readdir, readFile, writeFile } from "node:fs/promises";
import { rustItem, shipped } from "./check-claude-boundary.ts";
import { rustCode, stripRustTests } from "./check-structure.ts";

const TABLE = "components/store/src/account_protection.rs";
export const NAMES = "tools/account-names.json";

/** The Providers that have a row. */
export function rows(source: string): string[] {
  const table = /const ROWS: &\[Row\] = &\[([\s\S]*?)\n\];/.exec(source)?.[1];
  if (!table) throw new Error(`no rows in ${TABLE}`);
  return [...table.matchAll(/"([^"]+)"/g)].map((match) => match[1]!);
}

const VENDOR = /"((?:claude-code|matrix-pi[.-]anthropic|anthropic)(?:\.[a-z.]+)?)"/g;

interface List {
  path: string;
  item: string;
  /** Every name of the vendor in it. */
  names: string[];
  /** What it answers, and why its names differ. */
  why: string;
}

const CLIENT = "claude-code";
const KEY = "matrix-pi-anthropic";
const BACKENDS = ["claude-code.anthropic", "matrix-pi.anthropic"];
const SUBSCRIPTION = "claude-code.anthropic.subscription";

export const LISTS: List[] = [
  {
    path: "src/project_placement.rs",
    item: "PINNED_VENDOR_PROVIDERS",
    names: [CLIENT, KEY],
    why: "Providers with a fixed Machine",
  },
  {
    path: "src/project_placement.rs",
    item: "restriction_key",
    names: [CLIENT, KEY, ...BACKENDS, SUBSCRIPTION],
    why: "the same Provider under each name of a configuration",
  },
  {
    path: "src/project_placement/floor.rs",
    item: "unified_declaration",
    names: ["anthropic", KEY],
    why: "backends of the shared runtime; the official client is none",
  },
  {
    path: "src/admission/enforcement/egress_tracker.rs",
    item: "from_provider",
    names: [CLIENT, "anthropic", KEY, "matrix-pi.anthropic"],
    why: "names of programs; it also takes every name that contains the vendor's",
  },
  {
    path: "components/machine/src/machine_floor.rs",
    item: "vendor",
    names: [CLIENT, KEY, ...BACKENDS, SUBSCRIPTION],
    why: "the Machine's own list, for every name that a command can have",
  },
  {
    path: "components/server-accounts/src/server/provider_accounts/browser/families.rs",
    item: "pins",
    names: ["anthropic"],
    why: "the family of browser_families, together with the list of fixed Machines",
  },
  {
    path: "components/server-runtime/src/server/agents/catalog.rs",
    item: "admit_account",
    names: [CLIENT, KEY],
    why: "agents that need exactly one Machine",
  },
  {
    path: "components/store/src/store/automations.rs",
    item: "allows",
    names: [CLIENT, KEY, ...BACKENDS],
    why: "refused without a policy check; a subscription is no name of a Provider there",
  },
  {
    path: "src/supply.rs",
    item: "signed_package",
    names: ["anthropic", CLIENT, KEY],
    why: "which client and credential belong together",
  },
  {
    path: "components/store/src/provider_service/portable_accounts.rs",
    item: "protected_schemas",
    names: BACKENDS,
    why: "backends, to which the names of Providers are mapped before",
  },
  {
    path: "components/provider-sdk/src/backend.rs",
    item: "legacy_backend",
    names: [CLIENT, KEY, ...BACKENDS, "claude-code.deepseek"],
    why: "the name of a Provider and that of its backend",
  },
  {
    path: "components/store/src/store/transcript_source.rs",
    item: "ANTHROPIC",
    names: [CLIENT, KEY],
    why: "sessions that stay in the old store, also those of the same client elsewhere",
  },
  {
    path: "components/store/src/account_controls.rs",
    item: "custody_family",
    names: ["anthropic", CLIENT, KEY],
    why: "names that share one limit",
  },
  {
    path: "components/server-runtime/src/server/session_supervisor/snapshot.rs",
    item: "service_usage_provider",
    names: ["anthropic", CLIENT, KEY],
    why: "which usage card belongs to it",
  },
];

export function vendorNames(source: string, item: string): string[] {
  const names = [...rustItem(source, item).matchAll(VENDOR)].map((match) => match[1]!);
  return [...new Set(names)].sort();
}

const same = (a: string[], b: string[]) => a.join("\n") === b.join("\n");

// Antigravity is not searched: its client has many functions of its own, and its
// account rules go through the older lists.
const PROTECTED = /"(?:claude-code|matrix-pi[.-]anthropic)(?:\.anthropic[a-z.]*)?"/g;
const OLDER =
  /\b(?:native_only|named_only|no_default_account|supports_account_controls|EgressVendor\s*::\s*from_provider)\s*\(/g;

/** Places in production code that name such a Provider or ask an older list. */
export function named(path: string, source: string): number {
  if (!path.endsWith(".rs")) return [...source.matchAll(PROTECTED)].length;
  const { code } = stripRustTests(rustCode(source));
  // The code has blanks for the text of literals; the source has the text.
  const literals = [...source.matchAll(PROTECTED)].filter(
    (match) => code[match.index] === '"' && !/\S/.test(code.slice(match.index + 1, match.index + match[0].length - 1)),
  );
  const asks = [...code.matchAll(OLDER)].filter((match) => !/\bfn\s+$/.test(code.slice(0, match.index)));
  return literals.length + asks.length;
}

// The rules of Core. The Machine, the plugins and the client have locks of their own.
const POLICY = [
  "src",
  ...["store", "server-accounts", "server-runtime", "server-agent-api", "server-auth"].map(
    (crate) => `components/${crate}/src`,
  ),
  "contracts/actor-sdk-v1",
];

const testFile = /(?:_|\.|\/)tests?(?:\.|\/)|_tests\//;

async function files(directory: string): Promise<string[]> {
  const out: string[] = [];
  for (const entry of await readdir(directory, { withFileTypes: true })) {
    const child = `${directory}/${entry.name}`;
    if (entry.isDirectory()) {
      if (shipped(`${child}/`)) out.push(...(await files(child)));
    } else if (/\.(?:rs|ts)$/.test(child) && shipped(child)) out.push(child);
  }
  return out;
}

export type Recorded = Record<string, { count: number; why: string }>;

export function nameDifferences(now: Record<string, number>, recorded: Recorded): string[] {
  const out: string[] = [];
  for (const path of new Set([...Object.keys(now), ...Object.keys(recorded)])) {
    const [count, before] = [now[path] ?? 0, recorded[path]?.count ?? 0];
    if (count > before) out.push(`${path}: ${before} -> ${count} places name a protected Provider`);
    else if (!recorded[path]?.why.trim()) out.push(`${path}: no recorded reason`);
  }
  return out;
}

async function count(): Promise<Record<string, number>> {
  const out: Record<string, number> = {};
  for (const directory of POLICY) {
    for (const path of await files(directory)) {
      if (path === TABLE || testFile.test(path)) continue;
      const places = named(path, await readFile(path, "utf8"));
      if (places > 0) out[path] = places;
    }
  }
  return out;
}

async function main(argv: string[]): Promise<number> {
  const recorded = JSON.parse(await readFile(NAMES, "utf8")) as Recorded;
  const now = await count();
  const update = argv.indexOf("--update");
  if (update !== -1) {
    const path = argv[update + 1] ?? "";
    const why = argv.includes("--reason") ? (argv[argv.indexOf("--reason") + 1] ?? "").trim() : "";
    if (now[path] === undefined) delete recorded[path];
    else if (why.length < 12) throw new Error("--reason must say why the table does not answer it");
    else recorded[path] = { count: now[path], why };
    const sorted = Object.entries(recorded).sort(([a], [b]) => (a < b ? -1 : 1));
    await writeFile(NAMES, `${JSON.stringify(Object.fromEntries(sorted), null, 2)}\n`);
    return 0;
  }
  const found: string[] = [];
  const table = rows(await readFile(TABLE, "utf8"));
  for (const entry of await readdir("plugins")) {
    const manifest = await readFile(`plugins/${entry}/provider.json`, "utf8").catch(() => null);
    const id = manifest && (JSON.parse(manifest).id as string);
    if (id && !table.includes(id)) found.push(`Provider ${id} has no row in ${TABLE}`);
  }
  for (const { path, item, names } of LISTS) {
    const actual = vendorNames(await readFile(path, "utf8"), item);
    if (!same(actual, [...names].sort())) {
      found.push(`${path}#${item} names ${actual.join(", ") || "nobody"}; compare it with LISTS`);
    }
  }
  found.push(...nameDifferences(now, recorded));
  if (found.length > 0) {
    console.error(
      `Protected accounts:\n  ${found.join("\n  ")}\n` +
        `A rule asks the table (${TABLE}). If this place asks something else, record it:\n` +
        'bun tools/check-account-protection.ts --update <file> --reason "<why>"',
    );
    return 1;
  }
  console.log(`Protected accounts: ${table.length} rows, ${LISTS.length} other lists compared`);
  return 0;
}

if (import.meta.main) process.exit(await main(process.argv.slice(2)));
