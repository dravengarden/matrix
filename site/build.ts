import { mkdir, readdir, readFile, rm, writeFile } from "node:fs/promises";
import { resolve, sep } from "node:path";
import { parseArgs } from "node:util";
import { COPY, type Copy } from "./copy.ts";

/** The design at the site's address. `--preview` builds every direction. */
export const PUBLISHED = "plan";
export const DIRECTIONS = ["plan", "shift"] as const;
export type Direction = (typeof DIRECTIONS)[number];

const PUBLIC_URL = "https://dravengarden.github.io/matrix/";

interface PluginManifest {
  schema_version: number;
  id: string;
  version: string;
  component_release: string;
  publisher: string;
  kind:
    | "agent_provider"
    | "code_intelligence"
    | "authentication_provider"
    | "eval_metric_pack"
    | "telemetry_backend"
    | "workspace_extension"
    | "review_extension"
    | "memory_backend"
    | "call_profile"
    | "machine_browser"
    | "mcp_server";
  entrypoint: string;
}

interface ProviderDisplay {
  name: string;
  vendor: string;
  summary: string;
  accent: string;
  secondary_accent: string;
}

interface ProviderManifest {
  id: string;
  version: string;
  display: ProviderDisplay;
}

export interface SitePlugin {
  id: string;
  version: string;
  componentRelease: string;
  publisher: string;
  kind: PluginManifest["kind"];
  kindLabel: string;
  sourcePath: string;
  name: string;
  vendor: string;
  summary: string;
  accent: string;
  secondaryAccent: string;
}

const PLUGIN_ORDER = [
  "codex",
  "claude-code",
  "antigravity",
  "grok",
  "codex-deepseek",
  "claude-deepseek",
  "deepseek-harness",
  "matrix-pi-deepseek",
  "matrix-pi-openai",
  "matrix-pi-anthropic",
  "matrix-pi-gemini",
  "zed",
  "review",
  "zion",
  "github",
  "vasco",
  "fleet",
  "machine-browser",
  "better-auth",
  "passkey",
  "password",
  "google",
  "apple",
];

const PLUGIN_SOURCE_ROOTS = ["plugins", "examples/authentication"];

// Declaration order is the order of the list on the page.
const PLUGIN_KINDS = {
  agent_provider: "Agent Provider",
  call_profile: "Agent calls",
  code_intelligence: "Code Intelligence",
  memory_backend: "Memory",
  workspace_extension: "Workspace extension",
  review_extension: "Review extension",
  machine_browser: "Machine browser",
  mcp_server: "MCP server",
  authentication_provider: "Authentication",
  telemetry_backend: "Telemetry",
  eval_metric_pack: "Eval metric pack",
} satisfies Record<PluginManifest["kind"], string>;

const WEBSITE_PROVIDER_ACCENTS: Partial<Record<string, string>> = {
  codex: "#29252F",
  grok: "#44403C",
};

const AUTHENTICATION_PRESENTATION: Record<
  string,
  Omit<
    SitePlugin,
    | "id"
    | "name"
    | "version"
    | "componentRelease"
    | "publisher"
    | "kind"
    | "kindLabel"
    | "sourcePath"
  >
> = {
  "better-auth": {
    vendor: "Better Auth · OIDC",
    summary:
      "Self-hosted Better Auth (v1.7+) over strict OIDC: private_key_jwt Ed25519, EdDSA JWKS, max_age=0, RFC 9207 iss, and Back-Channel Logout.",
    accent: "#29252F",
    secondaryAccent: "#6E56CF",
  },
  passkey: {
    vendor: "WebAuthn",
    summary:
      "Hardware-backed Passkeys for primary sign-in and step-up verification with plugin-owned credential storage.",
    accent: "#6E56CF",
    secondaryAccent: "#168B78",
  },
  password: {
    vendor: "Local",
    summary:
      "Optional local password sign-in using the Controller's built-in password driver, with zero extra tables or browser code.",
    accent: "#4B5563",
    secondaryAccent: "#6E56CF",
  },
  google: {
    vendor: "Google · OIDC",
    summary:
      "Sign in with Google Accounts through signed OIDC endpoints and private server-side credentials.",
    accent: "#2F6FDB",
    secondaryAccent: "#168B78",
  },
  apple: {
    vendor: "Apple · OIDC",
    summary:
      "Sign in with Apple for a Services ID using ES256 client assertions and form_post callbacks.",
    accent: "#3F3D46",
    secondaryAccent: "#6E56CF",
  },
};

const NON_AGENT_PRESENTATION: Record<
  string,
  Omit<
    SitePlugin,
    "id" | "version" | "componentRelease" | "publisher" | "kind" | "kindLabel" | "sourcePath"
  >
> = {
  zed: {
    name: "Zed Code Intelligence",
    vendor: "Zed",
    summary:
      "Process-isolated symbols, hover, definitions, and references for every connected worktree.",
    accent: "#6E56CF",
    secondaryAccent: "#168B78",
  },
};

const SHOTS = ["desktop-team", "diff", "review", "phone-approval", "phone-sessions"];
const FONTS = "web/node_modules/@fontsource-variable";

/** Files next to the pages: source in the repository, name on the site. */
const SHARED_ASSETS: readonly (readonly [string, string])[] = [
  ["site/assets/matrix-tab-icon.svg", "assets/matrix-tab-icon.svg"],
  ["site/assets/matrix-tab-icon.ico", "assets/matrix-tab-icon.ico"],
  ["site/assets/matrix-brand-icon-512.png", "assets/matrix-logo-512.png"],
  ...SHOTS.flatMap((shot) =>
    ["light", "dark"].map(
      (theme) =>
        [`site/assets/shots/${shot}-${theme}.webp`, `assets/shots/${shot}-${theme}.webp`] as const,
    ),
  ),
];

const DIRECTION_FONTS: Record<Direction, readonly (readonly [string, string])[]> = {
  plan: [
    [`${FONTS}/ibm-plex-sans/files/ibm-plex-sans-latin-wght-normal.woff2`, "assets/plex.woff2"],
  ],
  shift: [
    [`${FONTS}/newsreader/files/newsreader-latin-wght-normal.woff2`, "assets/newsreader.woff2"],
  ],
};

const PUBLIC_SITE_FORBIDDEN_TEXT = [
  ["local filesystem path", /\/(?:home|Users|srv|mnt|Volumes)\/[^\s"'<>]+/u],
  [
    "private IPv4 address",
    /\b(?:10(?:\.\d{1,3}){3}|192\.168(?:\.\d{1,3}){2}|172\.(?:1[6-9]|2\d|3[01])(?:\.\d{1,3}){2})\b/u,
  ],
  ["email address", /\b[\w.%+-]+@[\w.-]+\.[a-z]{2,}\b/iu],
] as const;

export function assertPublicSiteContent(label: string, content: string | Uint8Array): void {
  const text = typeof content === "string" ? content : new TextDecoder().decode(content);

  for (const [description, pattern] of PUBLIC_SITE_FORBIDDEN_TEXT) {
    if (pattern.test(text)) {
      throw new Error(`${label} contains ${description}`);
    }
  }
}

function joinPath(...parts: string[]): string {
  return parts
    .filter(Boolean)
    .map((part, index) =>
      index === 0 ? part.replace(/\/+$/u, "") : part.replace(/^\/+|\/+$/gu, ""),
    )
    .join("/");
}

function escapeHtml(value: string): string {
  return value
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;")
    .replaceAll("'", "&#039;");
}

function assertHexColor(value: string, label: string): string {
  if (!/^#[\da-f]{6}$/iu.test(value)) {
    throw new Error(`${label} must be a six-digit hex color, got ${value}`);
  }
  return value;
}

async function readJson<T>(path: string): Promise<T> {
  return JSON.parse(await readFile(path, "utf8")) as T;
}

export async function loadSitePlugins(root: string): Promise<SitePlugin[]> {
  const manifests: Array<{ manifest: PluginManifest; sourcePath: string }> = [];
  const identities = new Set<string>();

  for (const sourceRoot of PLUGIN_SOURCE_ROOTS) {
    for (const entry of await readdir(joinPath(root, sourceRoot), {
      withFileTypes: true,
    })) {
      if (!entry.isDirectory()) continue;
      const sourcePath = joinPath(sourceRoot, entry.name);
      let manifest: PluginManifest;
      try {
        manifest = await readJson<PluginManifest>(joinPath(root, sourcePath, "plugin.json"));
      } catch (error) {
        if ((error as { code?: string }).code === "ENOENT") continue;
        throw error;
      }
      if (identities.has(manifest.id)) {
        throw new Error(`${manifest.id}: duplicate website Plugin identity`);
      }
      identities.add(manifest.id);
      manifests.push({ manifest, sourcePath });
    }
  }

  const plugins = await Promise.all(
    manifests.map(async ({ manifest, sourcePath }) => {
      if (manifest.schema_version !== 1) {
        throw new Error(
          `${manifest.id}: unsupported Plugin schema ${String(manifest.schema_version)}`,
        );
      }
      if (!Object.hasOwn(PLUGIN_KINDS, manifest.kind)) {
        throw new Error(`${manifest.id}: unsupported website Plugin kind`);
      }

      const shared = {
        id: manifest.id,
        version: manifest.version,
        componentRelease: manifest.component_release,
        publisher: manifest.publisher,
        kind: manifest.kind,
        kindLabel: PLUGIN_KINDS[manifest.kind],
        sourcePath,
      } as const;

      if (manifest.kind === "workspace_extension" || manifest.kind === "review_extension") {
        const contract = await readJson<{
          id: string;
          version: string;
          display_name: string;
          description: string;
        }>(joinPath(root, sourcePath, manifest.entrypoint));
        if (contract.id !== manifest.id || contract.version !== manifest.version)
          throw new Error(`${manifest.id}: extension identity mismatch`);
        return {
          ...shared,
          name: contract.display_name,
          vendor: manifest.publisher,
          summary: contract.description,
          accent: "#6E56CF",
          secondaryAccent: "#168B78",
        };
      }
      if (manifest.kind === "mcp_server") {
        const contract = await readJson<{
          id: string;
          version: string;
          display_name: string;
          description: string;
        }>(joinPath(root, sourcePath, manifest.entrypoint));
        if (contract.id !== manifest.id || contract.version !== manifest.version) {
          throw new Error(`${manifest.id}: mcp server identity mismatch`);
        }
        return {
          ...shared,
          name: contract.display_name,
          vendor: manifest.publisher,
          summary: contract.description,
          accent: "#1D4ED8",
          secondaryAccent: "#168B78",
        };
      }
      if (manifest.kind === "machine_browser") {
        const contract = await readJson<{
          id: string;
          version: string;
          display_name: string;
          description: string;
        }>(joinPath(root, sourcePath, manifest.entrypoint));
        if (contract.id !== manifest.id || contract.version !== manifest.version) {
          throw new Error(`${manifest.id}: machine browser identity mismatch`);
        }
        return {
          ...shared,
          name: contract.display_name,
          vendor: manifest.publisher,
          summary: contract.description,
          accent: "#1F6F8B",
          secondaryAccent: "#168B78",
        };
      }
      if (manifest.kind === "memory_backend" || manifest.kind === "call_profile") {
        const contract = await readJson<{
          id: string;
          version: string;
          display_name: string;
          description: string;
        }>(joinPath(root, sourcePath, manifest.entrypoint));
        if (contract.id !== manifest.id || contract.version !== manifest.version) {
          throw new Error(`${manifest.id}: session extension identity mismatch`);
        }
        const memory = manifest.kind === "memory_backend";
        return {
          ...shared,
          name: contract.display_name,
          vendor: manifest.publisher,
          summary: contract.description,
          accent: memory ? "#B4541A" : "#2F6FDB",
          secondaryAccent: "#168B78",
        };
      }
      if (manifest.kind === "authentication_provider") {
        const contract = await readJson<{
          id: string;
          version: string;
          display_name: string;
        }>(joinPath(root, sourcePath, manifest.entrypoint));
        if (contract.id !== manifest.id || contract.version !== manifest.version) {
          throw new Error(`${manifest.id}: authentication identity mismatch`);
        }
        const presentation = AUTHENTICATION_PRESENTATION[manifest.id];
        if (!presentation) {
          throw new Error(`${manifest.id}: missing website authentication presentation metadata`);
        }
        return {
          ...shared,
          name: contract.display_name,
          ...presentation,
        };
      }
      if (manifest.kind === "eval_metric_pack") {
        const pack = await readJson<{ schema: string; metrics: Array<{ domain: string }> }>(
          joinPath(root, sourcePath, manifest.entrypoint),
        );
        if (pack.schema !== "matrix.eval_metric_pack/v1" || !Array.isArray(pack.metrics)) {
          throw new Error(`${manifest.id}: unsupported eval metric pack`);
        }
        return {
          ...shared,
          name: manifest.id
            .split("-")
            .map((part) => (part === "mcp" ? "MCP" : part.charAt(0).toUpperCase() + part.slice(1)))
            .join(" "),
          vendor: "Matrix",
          summary: `${pack.metrics.length} declarative metrics for the Matrix Evals Controller registry.`,
          accent: "#168B78",
          secondaryAccent: "#6E56CF",
        };
      }
      if (manifest.kind !== "agent_provider") {
        const presentation = NON_AGENT_PRESENTATION[manifest.id];
        if (!presentation) {
          throw new Error(`${manifest.id}: missing website presentation metadata`);
        }
        return { ...shared, ...presentation };
      }

      const provider = await readJson<ProviderManifest>(
        joinPath(root, sourcePath, manifest.entrypoint),
      );
      if (provider.id !== manifest.id || provider.version !== manifest.version) {
        throw new Error(`${manifest.id}: Plugin and Provider identities diverge`);
      }

      const display = provider.display;
      const accent = assertHexColor(display.accent, `${manifest.id} accent`);

      return {
        ...shared,
        name: display.name,
        vendor: display.vendor,
        summary: display.summary,
        accent: WEBSITE_PROVIDER_ACCENTS[manifest.id] ?? accent,
        secondaryAccent: assertHexColor(
          display.secondary_accent,
          `${manifest.id} secondary accent`,
        ),
      };
    }),
  );

  const order = new Map(PLUGIN_ORDER.map((id, index) => [id, index]));
  plugins.sort(
    (left, right) =>
      (order.get(left.id) ?? Number.MAX_SAFE_INTEGER) -
        (order.get(right.id) ?? Number.MAX_SAFE_INTEGER) || left.id.localeCompare(right.id),
  );
  return plugins;
}

function pluginSourceUrl(plugin: SitePlugin): string {
  return `https://github.com/dravengarden/matrix/tree/main/${plugin.sourcePath
    .split("/")
    .map(encodeURIComponent)
    .join("/")}`;
}

/** One line for each kind of Plugin in the catalog. */
export function renderPluginList(plugins: SitePlugin[], copy: Copy): string {
  return (Object.keys(PLUGIN_KINDS) as PluginManifest["kind"][])
    .map((kind) => ({ kind, members: plugins.filter((plugin) => plugin.kind === kind) }))
    .filter(({ members }) => members.length > 0)
    .map(({ kind, members }) => {
      const links = members.map(
        (plugin) =>
          `<li><a href="${escapeHtml(pluginSourceUrl(plugin))}">${escapeHtml(plugin.name)}</a></li>`,
      );
      return `<div><dt>${copy[`kind.${kind}`]}</dt><dd><ul>${links.join("")}</ul></dd></div>`;
    })
    .join("\n");
}

export function renderPluginCatalog(plugins: SitePlugin[]): string {
  return (
    JSON.stringify(
      plugins.map((plugin) => ({
        id: plugin.id,
        name: plugin.name,
        vendor: plugin.vendor,
        summary: plugin.summary,
        kind: plugin.kind,
        version: plugin.version,
        component_release: plugin.componentRelease,
        publisher: plugin.publisher,
        source_url: pluginSourceUrl(plugin),
        accent: plugin.accent,
        secondary_accent: plugin.secondaryAccent,
      })),
      null,
      2,
    ) + "\n"
  );
}

function validatedOutputPath(root: string, requested: string): string {
  const rootPath = resolve(root);
  const output = resolve(rootPath, requested);

  if (!requested.trim() || output === rootPath || !output.startsWith(`${rootPath}${sep}`)) {
    throw new Error(`refusing unsafe website output path: ${output}`);
  }
  return output;
}

interface ShotSize {
  width: number;
  height: number;
}

/** Width and height of a lossy WebP file, to reserve its place on the page. */
function webpSize(content: Uint8Array): ShotSize {
  const view = new DataView(content.buffer, content.byteOffset, content.byteLength);
  if (new TextDecoder().decode(content.slice(8, 16)) !== "WEBPVP8 ") {
    throw new Error("screenshots must be lossy WebP files");
  }
  return { width: view.getUint16(26, true) & 0x3fff, height: view.getUint16(28, true) & 0x3fff };
}

function renderShot(name: string, alt: string, size: ShotSize, base: string, eager: boolean) {
  const file = (theme: string) => `${base}assets/shots/${name}-${theme}.webp`;
  return `<picture><source media="(prefers-color-scheme: dark)" srcset="${file("dark")}"><img src="${file(
    "light",
  )}" width="${size.width}" height="${size.height}" alt="${escapeHtml(alt)}"${
    eager ? ' fetchpriority="high"' : ' loading="lazy"'
  } decoding="async"></picture>`;
}

interface PageInput {
  template: string;
  copy: Copy;
  plugins: SitePlugin[];
  sizes: ReadonlyMap<string, ShotSize>;
  mark: string;
  /** Path from the page to the site's files, with its closing slash. */
  base: string;
  /** Path from the page to the same page in the other language. */
  other: string;
}

/**
 * Fill a page. `{{key}}` is a text of `copy.ts`; `{{SHOT name alt-key}}` is a
 * screenshot in light and dark (`SHOT!` loads it at once); the rest is below.
 */
export function renderPage(input: PageInput): string {
  const { template, copy, plugins, sizes, mark, base, other } = input;
  const url = copy.lang === "en" ? PUBLIC_URL : `${PUBLIC_URL}zh/`;
  const values: Record<string, string> = {
    BASE: base,
    OTHER: other,
    URL: url,
    SITE: PUBLIC_URL,
    PLUGINS: renderPluginList(plugins, copy),
  };
  let marks = 0;
  return template.replace(/\{\{([^}]+)\}\}/gu, (_whole, expression: string) => {
    const [key = "", name = "", alt = ""] = expression.trim().split(/\s+/u);
    if (key === "MARK") return mark.replaceAll("matrix-mark-", `matrix-mark-${++marks}-`);
    if (key === "SHOT" || key === "SHOT!") {
      const size = sizes.get(name);
      if (size === undefined) throw new Error(`unknown screenshot: ${name}`);
      return renderShot(name, copy[alt as keyof Copy], size, base, key === "SHOT!");
    }
    const value = values[key] ?? copy[key as keyof Copy];
    if (value === undefined) throw new Error(`unknown placeholder in the page: ${key}`);
    return value;
  });
}

/** Insert the pieces both designs share: `{{PART name}}` is `parts/name.html`. */
async function expandParts(root: string, template: string): Promise<string> {
  let page = template;
  for (const [whole, name] of template.matchAll(/\{\{PART ([a-z]+)\}\}/gu)) {
    const part = await readFile(joinPath(root, `site/parts/${name}.html`), "utf8");
    page = page.replace(whole, () => part.trimEnd());
  }
  return page;
}

/** Write one complete design: both languages, its styles, fonts and pictures. */
async function writeDirection(
  root: string,
  output: string,
  direction: Direction,
  plugins: SitePlugin[],
  absolute: string,
): Promise<void> {
  const source = joinPath(root, "site/directions", direction);
  const template = await expandParts(root, await readFile(joinPath(source, "page.html"), "utf8"));
  const styles = await readFile(joinPath(source, "styles.css"), "utf8");
  const mark = await readFile(joinPath(root, "site/assets/matrix-wordmark.svg"), "utf8");
  const sizes = new Map<string, ShotSize>();
  await mkdir(joinPath(output, "assets/shots"), { recursive: true });
  await mkdir(joinPath(output, "zh"), { recursive: true });
  for (const [from, to] of [...SHARED_ASSETS, ...DIRECTION_FONTS[direction]]) {
    const content = await readFile(joinPath(root, from));
    assertPublicSiteContent(from, content);
    const shot = /shots\/(.+)-light\.webp$/u.exec(to);
    if (shot?.[1] !== undefined) sizes.set(shot[1], webpSize(content));
    await writeFile(joinPath(output, to), content);
  }
  const page = { template, plugins, sizes, mark };
  const pages = {
    "index.html": renderPage({ ...page, copy: COPY.en, base: "./", other: "./zh/" }),
    "zh/index.html": renderPage({ ...page, copy: COPY.zh, base: "../", other: "../" }),
    // GitHub serves this page at any depth, so its links must not be relative.
    "404.html": renderPage({ ...page, copy: COPY.en, base: absolute, other: `${absolute}zh/` }),
    "styles.css": styles,
  };
  for (const [name, content] of Object.entries(pages)) {
    assertPublicSiteContent(`${direction}/${name}`, content);
    await writeFile(joinPath(output, name), content);
  }
}

export async function buildSite(
  root: string,
  requestedOutput = "site-dist",
  preview = false,
): Promise<string> {
  const output = validatedOutputPath(root, requestedOutput);
  const plugins = await loadSitePlugins(root);
  const catalog = renderPluginCatalog(plugins);
  assertPublicSiteContent("Plugin catalog", catalog);

  await rm(output, { recursive: true, force: true });
  await mkdir(output, { recursive: true });
  if (preview) {
    for (const direction of DIRECTIONS) {
      await writeDirection(root, joinPath(output, direction), direction, plugins, `/${direction}/`);
    }
    await writeFile(joinPath(output, "index.html"), PREVIEW_INDEX);
    return output;
  }

  await writeDirection(root, output, PUBLISHED, plugins, "/matrix/");
  await writeFile(joinPath(output, ".nojekyll"), "");
  await writeFile(joinPath(output, "plugins.json"), catalog);
  for (const file of ["robots.txt", "sitemap.xml"]) {
    const content = await readFile(joinPath(root, `site/${file}`), "utf8");
    assertPublicSiteContent(file, content);
    await writeFile(joinPath(output, file), content);
  }
  return output;
}

const PREVIEW_INDEX = `<!doctype html>
<html lang="en">
<meta charset="utf-8">
<meta name="viewport" content="width=device-width">
<meta name="color-scheme" content="light dark">
<title>Matrix website: two directions</title>
<body style="font: 1.1rem/1.6 system-ui; max-width: 36rem; margin: 15vh auto; padding: 0 1.25rem">
<h1 style="font-size: 1.4rem">Matrix website: two directions</h1>
<p><a href="plan/">Plan</a> (<a href="plan/zh/">中文</a>): the factory drawn as a floor plan.</p>
<p><a href="shift/">Shift</a> (<a href="shift/zh/">中文</a>): one morning, told with the product.</p>
`;

if (import.meta.main) {
  const { values } = parseArgs({
    options: {
      out: { type: "string", default: "site-dist" },
      preview: { type: "boolean", default: false },
    },
  });
  const output = await buildSite(process.cwd(), values.out, values.preview);
  console.log(`Matrix website built at ${output}`);
}
