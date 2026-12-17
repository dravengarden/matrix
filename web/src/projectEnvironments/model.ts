import type { EnvironmentDocument, EnvironmentFields } from "../api/projectEnvironments";

/** A change an agent asked the owner to approve. It travels in the URL
 * fragment, so it reaches neither a server log nor a referrer. The content is
 * untrusted: the owner reads it here and the server checks it again. */
export interface EnvironmentRequest {
  slug: string;
  revision: number;
  fields: EnvironmentFields;
}
const PARAMETER = "environment-request";
const SLUG = /^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$/;

const isRecord = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value);

const LIMITS = ["memory_mib", "cpu_weight", "tasks_max"] as const;
const only = (value: Record<string, unknown>, keys: readonly string[]): boolean =>
  Object.keys(value).every((key) => keys.includes(key));

/** A closed copy of a document, or `null`. What this returns is both shown and
 * sent, so a field that this client cannot show is never approved. */
export function readFields(value: unknown): EnvironmentFields | null {
  if (!isRecord(value)) return null;
  if (!only(value, ["project", "profile", "toolchain", "resources", "env", "access", "write"]))
    return null;
  const { project, profile, toolchain, resources = {}, env = {} } = value;
  if (typeof project !== "string" || !isRecord(resources) || !isRecord(env)) return null;
  if (!only(resources, LIMITS)) return null;
  const fields: EnvironmentFields = { project };
  for (const [key, choice] of [
    ["profile", profile],
    ["toolchain", toolchain],
  ] as const) {
    if (choice === undefined) continue;
    if (typeof choice !== "string") return null;
    fields[key] = choice;
  }
  const limits: NonNullable<EnvironmentFields["resources"]> = {};
  for (const key of LIMITS) {
    const limit = resources[key];
    // Matrix reads `null` as left out.
    if (limit === undefined || limit === null) continue;
    if (typeof limit !== "number" || !Number.isSafeInteger(limit)) return null;
    limits[key] = limit;
  }
  if (Object.keys(limits).length > 0) fields.resources = limits;
  const variables = Object.entries(env);
  if (variables.some(([, content]) => typeof content !== "string")) return null;
  if (variables.length > 0) fields.env = env as Record<string, string>;
  for (const key of ["access", "write"] as const) {
    const list = value[key] ?? [];
    if (!Array.isArray(list) || list.some((entry) => typeof entry !== "string")) return null;
    if (list.length > 0) fields[key] = list as string[];
  }
  return fields;
}

function decode(encoded: string): unknown {
  const binary = atob(encoded.replaceAll("-", "+").replaceAll("_", "/"));
  const bytes = Uint8Array.from(binary, (character) => character.charCodeAt(0));
  return JSON.parse(new TextDecoder("utf-8", { fatal: true }).decode(bytes));
}

export function hasEnvironmentRequest(hash: string): boolean {
  return new URLSearchParams(hash.replace(/^#/, "")).has(PARAMETER);
}

/** `null` when the link is damaged or asks for something unknown here. */
export function parseEnvironmentRequest(hash: string): EnvironmentRequest | null {
  const encoded = new URLSearchParams(hash.replace(/^#/, "")).get(PARAMETER) ?? "";
  if (!encoded) return null;
  let value: unknown;
  try {
    value = decode(encoded);
  } catch {
    return null;
  }
  if (!isRecord(value)) return null;
  const { slug, revision } = value;
  const fields = readFields(value.fields);
  if (typeof slug !== "string" || !SLUG.test(slug)) return null;
  if (typeof revision !== "number" || !Number.isSafeInteger(revision) || revision < 0) return null;
  return fields && { slug, revision, fields };
}

/** The fragment that opens an approval link in this window, or `null` when the
 * link is something else and belongs in another tab. */
export function inAppRequestHash(href: string, here: Location | URL): string | null {
  let link: URL;
  try {
    link = new URL(href, here.href);
  } catch {
    return null;
  }
  if (link.origin !== here.origin || link.pathname !== "/" || link.search) return null;
  const encoded = new URLSearchParams(link.hash.slice(1)).get(PARAMETER);
  if (!encoded) return null;
  const parameters = new URLSearchParams(here.hash.slice(1));
  parameters.set(PARAMETER, encoded);
  return `#${parameters}`;
}

/** The address that shows the same request in a browser. */
export function environmentRequestUrl(hash: string, origin: string): string {
  const encoded = new URLSearchParams(hash.slice(1)).get(PARAMETER) ?? "";
  return `${origin}/#${new URLSearchParams({ [PARAMETER]: encoded })}`;
}

/** True once the stored document is what the link asked for. */
export function requestIsStored(
  request: EnvironmentRequest,
  current: EnvironmentDocument | null | undefined,
): boolean {
  if (!current || current.archived || current.revision <= request.revision) return false;
  const stored = readFields(current.payload);
  return stored !== null && environmentRows(stored, request.fields).every((row) => !row.changed);
}

export function clearEnvironmentRequest(hash: string): string {
  const parameters = new URLSearchParams(hash.replace(/^#/, ""));
  parameters.delete(PARAMETER);
  const rest = parameters.toString();
  return rest ? `#${rest}` : "";
}

export interface EnvironmentRow {
  label: string;
  /** `null` is a variable that is not set. */
  before: string | null;
  after: string | null;
  changed: boolean;
}

/** What `components/wire/src/project_environment.rs` gives each profile. The
 * owner must see the limit that a profile brings, not only its name. */
const PROFILE_MEMORY_GIB = new Map([
  ["standard", 24],
  ["heavy-build", 40],
  ["host-admin", 40],
]);

/** Quoted, with invisible characters written out, so no value looks like
 * another or like a missing one. */
const literal = (content: string): string =>
  JSON.stringify(content).replace(
    /[\p{Cc}\p{Cf}\p{Zl}\p{Zp}]/gu,
    (character) => `\\u{${(character.codePointAt(0) ?? 0).toString(16)}}`,
  );

function settings(fields: EnvironmentFields): [label: string, shown: string][] {
  const profile = fields.profile ?? "standard";
  const gib = PROFILE_MEMORY_GIB.get(profile);
  const memory = fields.resources?.memory_mib ?? (gib === undefined ? undefined : gib * 1024);
  return [
    ["Project", fields.project],
    ["Profile", profile === "host-admin" ? "host-admin (no isolation)" : profile],
    ["Tools", fields.toolchain ?? "auto"],
    ["Memory", memory === undefined ? "Set by the profile" : `${memory} MiB`],
    ["CPU weight", String(fields.resources?.cpu_weight ?? 100)],
    ["Process limit", String(fields.resources?.tasks_max ?? 32_768)],
  ];
}

/** Every setting of both documents, with defaults filled in. */
export function environmentRows(
  before: EnvironmentFields | null,
  after: EnvironmentFields,
): EnvironmentRow[] {
  // A first document does not change which project it names.
  const old = settings(before ?? { project: after.project });
  const rows: Omit<EnvironmentRow, "changed">[] = settings(after).map(([label, shown], index) => ({
    label,
    before: old[index]?.[1] ?? null,
    after: shown,
  }));
  const variables = (fields: EnvironmentFields | null) =>
    new Map(Object.entries(fields?.env ?? {}).map(([name, content]) => [name, literal(content)]));
  const [had, gets] = [variables(before), variables(after)];
  for (const name of new Set([...had.keys(), ...gets.keys()])) {
    rows.push({
      label: `Variable ${name}`,
      before: had.get(name) ?? null,
      after: gets.get(name) ?? null,
    });
  }
  // One row for each entry, so that an added one cannot hide in a long list.
  for (const [key, label] of [
    ["access", "Access"],
    ["write", "Can change"],
  ] as const) {
    const [had, gets] = [new Set(before?.[key]), new Set(after[key])];
    for (const entry of new Set([...had, ...gets])) {
      rows.push({
        label: `${label} ${literal(entry)}`,
        before: had.has(entry) ? "Allowed" : null,
        after: gets.has(entry) ? "Allowed" : null,
      });
    }
  }
  return rows.map((row) => ({ ...row, changed: row.before !== row.after }));
}
