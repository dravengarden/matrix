// Run with --main-store for the domain and source report (TSV).
// Phase 1: conservative static inventory of legacy Session mutation edges.
// It is a discovery/ratchet, not a proof of transaction or admission safety.
// Later phases replace each legacy edge with a typed authority capability.
import { readdir, readFile, writeFile } from "node:fs/promises";
import {
  type Access,
  key,
  mainAccess,
  migrationAccess,
  scriptAccess,
  report,
} from "./main-store.ts";
import { join } from "node:path";
import { measured, rustCode, stripRustTests } from "./check-structure.ts";

export type Counts = Record<string, number>;
export type Inventory = Record<string, Counts>;
const baselinePath = "tools/session-mutation-inventory.json";
const writerName =
  /^(?:add|activate|admit|apply|arm|assign|attach|begin|bump|cancel|claim|clear|close|commit|create|delete|detach|drain|drop|edit|emit|enqueue|finish|fire|freeze|heal|insert|install|mark|move|mutate|note|observe|park|persist|pop|project|publish|purge|push|put|rearm|record|recover|release|reload|remove|repair|replace|repin|reserve|reset|restore|retire|rollback|schedule|set|settle|stage|stop|submit|sync|take|trash|transfer|unschedule|update|upsert|withdraw|write)(?:_|$)/;

export function writerNames(code: string): Set<string> {
  const names = new Set<string>();
  for (const match of code.matchAll(/\b(?:async\s+)?fn\s+([a-z_][a-z0-9_]*)\s*(?:<|\()/g)) {
    if (writerName.test(match[1]!)) names.add(match[1]!);
  }
  return names;
}

function bump(counts: Counts, key: string): void {
  counts[key] = (counts[key] ?? 0) + 1;
}

// Strip the same test spans as the structure ratchet, but retain original
// SQL literals in production spans. Offset-preserving lexer is shared.
export function inventorySource(
  source: string,
  writers: Set<string>,
  { code, spans } = stripRustTests(rustCode(source)),
): Counts {
  let production = source;
  for (const [start, end] of spans) {
    production =
      production.slice(0, start) +
      production.slice(start, end).replace(/[^\n]/g, " ") +
      production.slice(end);
  }
  const counts: Counts = {};
  for (const m of code.matchAll(/(?:\.|::)\s*([a-z_][a-z0-9_]*)\s*(?:\(|::\s*<)/g)) {
    // Generic collection/transaction method names are not necessarily Hub
    // mutations. The dedicated SQL/lock/StoreWrite inventories capture
    // their authority edges; count simple names only on an explicit Hub.
    const name = m[1]!;
    const receiver = code.slice(Math.max(0, (m.index ?? 0) - 40), m.index);
    if (writers.has(name) && (name.includes("_") || /\bhub\s*$|\bHub\s*$/.test(receiver))) {
      bump(counts, `call:${name}`);
    }
  }
  for (const m of code.matchAll(/\bStoreWrite\s*::\s*([A-Z][A-Za-z0-9_]*)/g)) {
    bump(counts, `store_write:${m[1]}`);
  }
  for (const m of code.matchAll(
    /\b(sessions|settings|folders|pending_commit_lock|order_widget_write|order_session_clear|with_portable_account|with_native_session_\w+|runtime_projection_guard|DispatchOwnership)\s*(?:\.\s*lock\s*\(|\(|::)/g,
  )) {
    bump(counts, `ordering:${m[1]}`);
  }
  for (const m of production.matchAll(
    /\b(INSERT\s+INTO|UPDATE|DELETE\s+FROM|REPLACE\s+INTO)\s+([a-z_][a-z0-9_]*)\b/gi,
  )) {
    // Conservative: include SQL-like comments and literal fragments too,
    // so an unusual query builder cannot silently bypass inventory.
    const table = m[2]!.toLowerCase();
    if (
      /^(sessions$|events$|settings$|wakeups$|session_|prompt_dispatch|managed_call|automation_run|provider_account|folder_|draft_|execution_)/.test(
        table,
      )
    ) {
      bump(counts, `sql:${m[1]!.toLowerCase().replace(/\s+/g, "_")}:${table}`);
    }
  }
  for (const m of code.matchAll(/\bSESSION_[A-Z0-9_]+(?:_PREFIX|_SETTING)\b/g)) {
    bump(counts, `setting:${m[0]}`);
  }
  return Object.fromEntries(Object.entries(counts).sort(([a], [b]) => a.localeCompare(b)));
}

async function files(path: string, scripts = false): Promise<string[]> {
  const out: string[] = [];
  for (const entry of await readdir(path, { withFileTypes: true })) {
    const child = join(path, entry.name);
    if (entry.isDirectory()) {
      if (!["tests", "fixtures", "target", "node_modules", "vendor"].includes(entry.name)) {
        out.push(...(await files(child, scripts)));
      }
    } else if (
      entry.isFile() &&
      (scripts
        ? /\.(?:ts|py)$/.test(child) && !/(?:^|[_.-])tests?\./.test(entry.name)
        : child.endsWith(".rs") && measured(child))
    ) {
      out.push(child);
    }
  }
  return out;
}

export async function collect(access: Access[] = []): Promise<Inventory> {
  const paths = await files("src");
  for (const component of await readdir("components", { withFileTypes: true })) {
    if (!component.isDirectory()) continue;
    const root = join("components", component.name);
    if ((await readdir(root)).includes("src")) paths.push(...(await files(join(root, "src"))));
  }
  const sources = await Promise.all(
    paths.sort().map(async (path) => [path, await readFile(path, "utf8")] as const),
  );
  const names = new Set<string>();
  for (const [path, source] of sources) {
    if (
      path === "src/core.rs" ||
      path.startsWith("src/core/") ||
      path.startsWith("components/store/src/store")
    ) {
      for (const name of writerNames(stripRustTests(rustCode(source)).code)) names.add(name);
    }
  }
  const inventory: Inventory = {};
  for (const [path, source] of sources) {
    const parsed = stripRustTests(rustCode(source));
    access.push(...mainAccess(path, source, parsed.code));
    if (!/^(src|components\/(store|server|server-[^/]+))\//.test(path)) continue;
    const counts = inventorySource(source, names, parsed);
    if (Object.keys(counts).length > 0) inventory[path] = counts;
  }
  for (const root of ["tools", ".agents/skills/model-intel/scripts"]) {
    const paths = await files(root, true);
    for (const path of paths.sort())
      access.push(...scriptAccess(path, await readFile(path, "utf8")));
  }
  access.push(...(await migrationAccess()));
  for (const edge of access) if (edge.write) bump((inventory[edge.path] ??= {}), key(edge));
  return inventory;
}

export function growth(actual: Inventory, baseline: Inventory, mainOnly = false): string[] {
  const errors: string[] = [];
  for (const [path, counts] of Object.entries(actual)) {
    for (const [edge, count] of Object.entries(counts)) {
      if (mainOnly && !edge.startsWith("main:")) continue;
      const prior = baseline[path]?.[edge] ?? 0;
      if (count > prior) errors.push(`${path}: ${edge} ${prior} -> ${count}`);
    }
  }
  return errors;
}

if (import.meta.main) {
  const access: Access[] = [];
  const actual = await collect(access);
  const list = process.argv.includes("--main-store");
  if (list) console.log(report(access));
  const snapshot = process.argv.includes("--snapshot");
  const baseline = JSON.parse(await readFile(baselinePath, "utf8")) as Inventory;
  // A phase snapshot may prune Main writes but must never admit a new one.
  const errors = growth(actual, baseline, snapshot);
  if (errors.length) {
    console.error("New mutation edges (inspect with --main-store):\n" + errors.join("\n"));
    process.exitCode = 1;
  } else if (snapshot) {
    await writeFile(baselinePath, `${JSON.stringify(actual, null, 2)}\n`);
  } else if (!list) {
    console.log(`Session mutation inventory: ${Object.keys(actual).length} files, no growth`);
  }
}
