// Completeness of the Hub sunset inventory: every table of the main Store,
// settings key, Hub field and StoreWrite message has a row with a target and a
// stage, and every row names something that exists.
//
// It cannot see a settings key that is written by SQL without a constant in
// settings_keys.rs, statics, files or loops. Those are compared by hand.
import { Database } from "bun:sqlite";
import { readdir, readFile } from "node:fs/promises";
import { join } from "node:path";
import { rustCode } from "./check-structure.ts";

export const INVENTORY = "specs/changes/chg-n24pzc-hub-sunset/inventory.md";

export type Row = { kind: string; names: string[]; target: string; stage: string; closed: boolean };

/** The rows below one heading. `closed` rows may only name what exists. */
export function rows(markdown: string, heading: string): Row[] {
  const start = markdown.indexOf(`\n## ${heading}\n`);
  if (start < 0) throw new Error(`${INVENTORY}: no section "${heading}"`);
  const body = markdown.slice(start + 1).split(/\n## /)[0]!;
  // One sentence may give the stage of a whole section.
  const shared = /^All retire with Stages? ([^.]+)\./m.exec(body)?.[1] ?? "";
  const result: Row[] = [];
  let header: string[] = [];
  for (const line of body.split("\n")) {
    if (!line.startsWith("|")) {
      header = [];
      continue;
    }
    const cells = line
      .split("|")
      .slice(1, -1)
      .map((cell) => cell.trim());
    if (header.length === 0) header = cells;
    else if (!cells.every((cell) => /^:?-+:?$/.test(cell))) {
      const cell = (name: string) => cells[header.indexOf(name)] ?? "";
      const own = cells[0]!.replace(/\([^)]*\)/g, "");
      result.push({
        kind: header[0]!,
        names: [...own.matchAll(/`([^`]+)`/g)].map((match) => match[1]!.split(":")[0]!),
        target: cell("Target") || cell("Replaced by"),
        stage: header.includes("Stage") ? cell("Stage") : shared,
        closed: !header.includes("What they are"),
      });
    }
  }
  return result;
}

export function compare(what: string, listed: Row[], actual: Iterable<string>): string[] {
  const errors: string[] = [];
  const exists = new Set(actual);
  const seen = new Set<string>();
  for (const row of listed) {
    for (const name of row.names) {
      if (row.closed && seen.has(name)) errors.push(`${what} ${name}: listed twice`);
      seen.add(name);
      if (row.closed && !exists.has(name)) errors.push(`${what} ${name}: does not exist`);
      if (row.target === "") errors.push(`${what} ${name}: no target`);
      if (!/^(—|\d+(, \d+)*( and \d+)?)$/.test(row.stage)) {
        errors.push(`${what} ${name}: no stage`);
      }
    }
  }
  for (const name of exists) {
    if (!seen.has(name)) errors.push(`${what} ${name}: not in the inventory`);
  }
  return errors;
}

/** The body between the braces of a struct or enum. */
function body(source: string, declaration: RegExp): string {
  const code = rustCode(source);
  const found = declaration.exec(code);
  if (!found) throw new Error(`no ${declaration.source}`);
  const start = found.index + found[0].length;
  let depth = 1;
  let end = start;
  for (; depth > 0 && end < code.length; end++) {
    if (code[end] === "{") depth++;
    else if (code[end] === "}") depth--;
  }
  return code.slice(start, end - 1);
}

export function fields(source: string, name: string): string[] {
  const text = body(source, new RegExp(`\\bstruct ${name}\\s*\\{`));
  return [...text.matchAll(/^ {4}(?:pub(?:\([^)]*\))? )?([a-z_][a-z0-9_]*)\s*:/gm)].map(
    (match) => match[1]!,
  );
}

export function variants(source: string, name: string): string[] {
  const text = body(source, new RegExp(`\\benum ${name}\\s*\\{`));
  return [...text.matchAll(/^ {4}([A-Z][A-Za-z0-9]*)/gm)].map((match) => match[1]!);
}

export function settingsKeys(source: string): string[] {
  return [...source.matchAll(/\bconst [A-Z0-9_]+\s*:\s*&str\s*=\s*"([^"]+)"/g)].map(
    (match) => match[1]!.split(":")[0]!,
  );
}

async function migrations(directory: string): Promise<string[]> {
  const names = (await readdir(directory)).filter((name) => name.endsWith(".sql")).sort();
  return Promise.all(names.map((name) => readFile(join(directory, name), "utf8")));
}

/** The tables left after all SQLite migrations. */
export function sqliteTables(scripts: string[]): string[] {
  const db = new Database(":memory:");
  // The migration runner owns this one, and a migration reads it.
  db.exec(
    "CREATE TABLE _sqlx_migrations(version BIGINT PRIMARY KEY, description TEXT, " +
      "installed_on TIMESTAMP, success BOOLEAN, checksum BLOB, execution_time BIGINT)",
  );
  for (const script of scripts) db.exec(script);
  const found = db
    .query("SELECT name FROM sqlite_schema WHERE type='table' AND name NOT LIKE 'sqlite_%'")
    .all() as { name: string }[];
  db.close();
  return found.map((row) => row.name);
}

/** The same for PostgreSQL, from the statements, because no server is here. */
export function postgresTables(scripts: string[]): string[] {
  const tables = new Set(["_sqlx_migrations"]);
  const statement =
    /\bCREATE TABLE (?:IF NOT EXISTS )?(\w+)|\bDROP TABLE (?:IF EXISTS )?([\w\s,]+?)(?: CASCADE)?;|\bALTER TABLE (?:IF EXISTS )?(\w+)\s+RENAME TO (\w+)/gi;
  for (const script of scripts) {
    for (const match of script.replace(/--.*$/gm, "").matchAll(statement)) {
      if (match[1]) tables.add(match[1]);
      for (const name of match[2]?.split(",") ?? []) tables.delete(name.trim());
      if (match[3] && tables.delete(match[3])) tables.add(match[4]!);
    }
  }
  return [...tables];
}

if (import.meta.main) {
  const inventory = await readFile(INVENTORY, "utf8");
  const core = await readFile("src/core.rs", "utf8");
  const state = await readFile("components/server-runtime/src/server/state.rs", "utf8");
  const keys = await readFile("components/store/src/model/settings_keys.rs", "utf8");
  const tables = new Set([
    ...sqliteTables(await migrations("migrations/sqlite")),
    ...postgresTables([
      ...(await migrations("migrations")),
      // Tables without a migration.
      await readFile("components/store/src/store/retired_ci.rs", "utf8"),
    ]),
  ]);
  // Evals keeps its own file on SQLite; the inventory lists these with the files.
  for (const table of tables) if (table.startsWith("eval_")) tables.delete(table);
  // The second table of that section lists statics.
  const shared = rows(inventory, "Shared memory outside `HubInner`").filter(
    (row) => row.kind === "Fields",
  );
  const errors = [
    ...compare("table", rows(inventory, "Durable tables"), tables),
    ...compare("settings key", rows(inventory, "Settings keys"), settingsKeys(keys)),
    ...compare(
      "Session field",
      rows(inventory, "Hub memory per session (`struct Session`)"),
      fields(core, "Session"),
    ),
    ...compare(
      "HubInner field",
      rows(inventory, "Hub memory for the whole server (`struct HubInner`)"),
      fields(core, "HubInner"),
    ),
    ...compare("AppState field", shared, fields(state, "AppState")),
    ...compare("message", rows(inventory, "`StoreWrite` messages"), variants(core, "StoreWrite")),
  ];
  if (errors.length > 0) {
    console.error(`${INVENTORY} is not complete:\n${errors.join("\n")}`);
    process.exitCode = 1;
  } else {
    console.log(`Hub sunset inventory: ${tables.size} tables, all named with target and stage`);
  }
}
