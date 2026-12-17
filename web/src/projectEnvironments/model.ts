import type { EnvironmentFields } from "../api/projectEnvironments";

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
const MAX_ENCODED = 64 * 1024;

const isRecord = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value);

function decode(encoded: string): unknown {
  const binary = atob(encoded.replaceAll("-", "+").replaceAll("_", "/"));
  const bytes = Uint8Array.from(binary, (character) => character.charCodeAt(0));
  return JSON.parse(new TextDecoder("utf-8", { fatal: true }).decode(bytes));
}

export function hasEnvironmentRequest(hash: string): boolean {
  return new URLSearchParams(hash.replace(/^#/, "")).has(PARAMETER);
}

/** `null` when the link is damaged. */
export function parseEnvironmentRequest(hash: string): EnvironmentRequest | null {
  const encoded = new URLSearchParams(hash.replace(/^#/, "")).get(PARAMETER) ?? "";
  if (!encoded || encoded.length > MAX_ENCODED) return null;
  let value: unknown;
  try {
    value = decode(encoded);
  } catch {
    return null;
  }
  if (!isRecord(value) || !isRecord(value.fields)) return null;
  const { slug, revision, fields } = value;
  if (typeof slug !== "string" || !SLUG.test(slug)) return null;
  if (typeof revision !== "number" || !Number.isSafeInteger(revision) || revision < 0) return null;
  if (typeof fields.project !== "string") return null;
  return { slug, revision, fields: fields as unknown as EnvironmentFields };
}

export function clearEnvironmentRequest(hash: string): string {
  const parameters = new URLSearchParams(hash.replace(/^#/, ""));
  parameters.delete(PARAMETER);
  const rest = parameters.toString();
  return rest ? `#${rest}` : "";
}

export interface EnvironmentRow {
  label: string;
  before: string;
  after: string;
  changed: boolean;
}

const LABELS: Record<string, string> = {
  project: "Project",
  profile: "Profile",
  toolchain: "Tools",
  "resources.memory_mib": "Memory",
  "resources.cpu_weight": "CPU weight",
  "resources.tasks_max": "Process limit",
};
const DEFAULTS: Record<string, string> = { profile: "standard", toolchain: "auto" };
/** What `components/wire/src/project_environment.rs` gives each profile. The
 * owner must see the limit that a profile brings, not only its name. */
const PROFILE_MEMORY_GIB: Record<string, number> = { standard: 24, "heavy-build": 40 };
const PROFILE_LIMITS: Record<string, string> = {
  "resources.cpu_weight": "100",
  "resources.tasks_max": "32768",
};

function fallbackFor(key: string, fields: Map<string, string>): string {
  if (key === "resources.memory_mib") {
    const gib = PROFILE_MEMORY_GIB[fields.get("profile") ?? "standard"];
    return gib === undefined ? "Profile default" : `${gib * 1024} MiB`;
  }
  return DEFAULTS[key] ?? PROFILE_LIMITS[key] ?? "Not set";
}

function flatten(value: unknown, prefix: string, into: Map<string, string>): void {
  if (isRecord(value)) {
    for (const [key, child] of Object.entries(value)) {
      flatten(child, prefix ? `${prefix}.${key}` : key, into);
    }
    return;
  }
  if (prefix === "resources.memory_mib" && typeof value === "number") {
    into.set(prefix, `${value} MiB`);
    return;
  }
  into.set(prefix, typeof value === "string" ? value : JSON.stringify(value));
}

/** Every field of both documents. A key this client does not know is shown by
 * its own name, so nothing is approved unseen. */
export function environmentRows(
  before: EnvironmentFields | null,
  after: EnvironmentFields,
): EnvironmentRow[] {
  const old = new Map<string, string>();
  const next = new Map<string, string>();
  if (before) flatten(before, "", old);
  flatten(after, "", next);
  const keys = [...new Set([...Object.keys(LABELS), ...old.keys(), ...next.keys()])];
  return keys.map((key) => {
    const row = {
      label: LABELS[key] ?? key.replace(/^env\./, "Variable "),
      // A first document does not change which project it names.
      before: old.get(key) ?? (key === "project" ? next.get(key) : undefined) ?? fallbackFor(key, old),
      after: next.get(key) ?? fallbackFor(key, next),
    };
    return { ...row, changed: row.before !== row.after };
  });
}
