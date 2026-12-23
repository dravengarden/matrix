import { mkdir, readdir, readFile, rm, writeFile } from "node:fs/promises";
import { resolve, sep } from "node:path";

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
    | "document_translator"
    | "telemetry_backend"
    | "workspace_extension"
    | "review_extension"
    | "memory_backend"
    | "call_profile"
    | "machine_browser"
    | "mcp_server";
  entrypoint: string;
}

interface GradientStop {
  offset_percent: number;
  color: string;
}

interface ProviderDisplay {
  name: string;
  vendor: string;
  summary: string;
  accent: string;
  secondary_accent: string;
  mark_view_box: string;
  mark_path: string;
  mark_fill?: string;
  mark_gradient?: {
    x1_percent: number;
    y1_percent: number;
    x2_percent: number;
    y2_percent: number;
    stops: GradientStop[];
  };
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
  accentLight: string;
  accentDark: string;
  secondaryAccent: string;
  markViewBox: string;
  markPath: string;
  markMode: "fill" | "stroke";
  markFill?: string;
  markGradient?: ProviderDisplay["mark_gradient"];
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

// Declaration order is the website filter order.
const PLUGIN_KINDS = {
  agent_provider: {
    label: "Agent Provider",
    filterLabel: "Agent Providers",
    translation: "agent",
  },
  code_intelligence: {
    label: "Code Intelligence",
    filterLabel: "Code Intelligence",
    translation: "code",
  },
  call_profile: { label: "Agent calls", filterLabel: "Agent calls", translation: "calls" },
  memory_backend: { label: "Memory", filterLabel: "Memory", translation: "memory" },
  workspace_extension: {
    label: "Workspace extension",
    filterLabel: "Workspace extensions",
    translation: "extension",
  },
  review_extension: {
    label: "Review extension",
    filterLabel: "Review extensions",
    translation: "review",
  },
  machine_browser: {
    label: "Machine browser",
    filterLabel: "Machine browser",
    translation: "browser",
  },
  mcp_server: {
    label: "MCP server",
    filterLabel: "MCP servers",
    translation: "mcp",
  },
  authentication_provider: {
    label: "Authentication",
    filterLabel: "Authentication",
    translation: "authentication",
  },
  telemetry_backend: { label: "Telemetry", filterLabel: "Telemetry", translation: "telemetry" },
  eval_metric_pack: {
    label: "Eval metric pack",
    filterLabel: "Eval metric packs",
    translation: "evals",
  },
  document_translator: {
    label: "Document translator",
    filterLabel: "Document translators",
    translation: "translator",
  },
} satisfies Record<
  PluginManifest["kind"],
  { label: string; filterLabel: string; translation: string }
>;

const WEBSITE_PROVIDER_ACCENTS: Partial<Record<string, { light: string; dark: string }>> = {
  codex: { light: "#29252F", dark: "#F0ECF8" },
  grok: { light: "#44403C", dark: "#E8E4DC" },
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
    accentLight: "#29252F",
    accentDark: "#E6E1F2",
    secondaryAccent: "#6E56CF",
    markViewBox: "0 0 24 24",
    markPath: "M12 3 5 6v6c0 4.5 3 7.7 7 9 4-1.3 7-4.5 7-9V6l-7-3Zm-2.5 9.2 1.8 1.8 3.7-4",
    markMode: "stroke",
  },
  passkey: {
    vendor: "WebAuthn",
    summary:
      "Hardware-backed Passkeys for primary sign-in and step-up verification with plugin-owned credential storage.",
    accentLight: "#6E56CF",
    accentDark: "#B99AF3",
    secondaryAccent: "#168B78",
    markViewBox: "0 0 24 24",
    markPath: "M7.5 11.5a4.5 4.5 0 1 0 9 0 4.5 4.5 0 1 0-9 0ZM12 16v5m0-2.5h3",
    markMode: "stroke",
  },
  password: {
    vendor: "Local",
    summary:
      "Optional local password sign-in using the Controller's built-in password driver, with zero extra tables or browser code.",
    accentLight: "#4B5563",
    accentDark: "#CBD5E1",
    secondaryAccent: "#6E56CF",
    markViewBox: "0 0 24 24",
    markPath: "M6 11h12v9H6v-9Zm3 0V8a3 3 0 0 1 6 0v3",
    markMode: "stroke",
  },
  google: {
    vendor: "Google · OIDC",
    summary:
      "Sign in with Google Accounts through signed OIDC endpoints and private server-side credentials.",
    accentLight: "#2F6FDB",
    accentDark: "#8DB4FF",
    secondaryAccent: "#168B78",
    markViewBox: "0 0 24 24",
    markPath:
      "M12 3a9 9 0 1 0 0 18 9 9 0 1 0 0-18ZM3.5 12h17M12 3a13 13 0 0 1 0 18M12 3a13 13 0 0 0 0 18",
    markMode: "stroke",
  },
  apple: {
    vendor: "Apple · OIDC",
    summary:
      "Sign in with Apple for a Services ID using ES256 client assertions and form_post callbacks.",
    accentLight: "#3F3D46",
    accentDark: "#E4E2EC",
    secondaryAccent: "#6E56CF",
    markViewBox: "0 0 24 24",
    markPath: "M12 3a9 9 0 1 0 0 18 9 9 0 1 0 0-18Zm-3.2 9.2 2.2 2.2 4.4-4.6",
    markMode: "stroke",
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
    accentLight: "#6E56CF",
    accentDark: "#9E8CFC",
    secondaryAccent: "#168B78",
    markViewBox: "0 0 24 24",
    markPath: "M8 6 2.75 12 8 18M16 6l5.25 6L16 18M14 3l-4 18",
    markMode: "stroke",
  },
};

const REQUIRED_ASSETS = [
  ["site/assets/matrix-themes-preview.svg", "assets/matrix-themes-preview.svg"],
  ["site/assets/matrix-tab-icon.svg", "assets/matrix-tab-icon.svg"],
  ["site/assets/matrix-hero-devices-dark-v5.webp", "assets/matrix-hero-devices-dark.webp"],
  ["site/assets/matrix-desktop-surface-dark-v3.webp", "assets/matrix-desktop-surface-dark.webp"],
  ["site/assets/matrix-mobile-dark-v3.webp", "assets/matrix-mobile-dark.webp"],
  ["site/assets/matrix-tab-icon-16.png", "assets/matrix-tab-icon-16.png"],
  ["site/assets/matrix-tab-icon-32.png", "assets/matrix-tab-icon-32.png"],
  ["site/assets/matrix-tab-icon.ico", "assets/matrix-tab-icon.ico"],
  ["site/assets/matrix-brand-icon-512.png", "assets/matrix-logo-512.png"],
  ["site/assets/matrix-brand-icon-512.png", "assets/matrix-brand-mark.png"],
  ["site/assets/matrix-hero-devices-light-v4.webp", "assets/matrix-hero-devices-light.webp"],
  ["site/assets/matrix-desktop-surface-light-v2.webp", "assets/matrix-desktop-surface-light.webp"],
  ["site/assets/matrix-mobile-light-v2.webp", "assets/matrix-mobile-light.webp"],
] as const;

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

function assertGenericDemoMachineLabels(html: string): void {
  const labels = [...html.matchAll(/data-demo-machine="([^"]+)"/gu)].map((match) =>
    match[1].trim(),
  );
  const expected = [
    "Machine 01",
    "Machine 02",
    "Machine 03",
    "Machine 01",
    "Machine 02",
    "Machine 03",
  ];

  if (labels.join("|") !== expected.join("|")) {
    throw new Error("hero and topology must use exactly three generic demo Machine labels");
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
        kindLabel: PLUGIN_KINDS[manifest.kind].label,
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
          accentLight: "#6E56CF",
          accentDark: "#9E8CFC",
          secondaryAccent: "#168B78",
          markViewBox: "0 0 24 24",
          markPath: "M3 3h7v4h4V3h7v7h-4v4h4v7h-7v-4h-4v4H3v-7h4v-4H3Z",
          markMode: "stroke" as const,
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
          accentLight: "#1D4ED8",
          accentDark: "#93C5FD",
          secondaryAccent: "#168B78",
          markViewBox: "0 0 24 24",
          markPath: "M4 6h16M4 12h16M4 18h10",
          markMode: "stroke" as const,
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
          accentLight: "#1F6F8B",
          accentDark: "#7CC4DD",
          secondaryAccent: "#168B78",
          markViewBox: "0 0 24 24",
          markPath: "M3 5h18v12H3V5Zm0 4h18M7 7h.01M10 7h.01M9 21h6",
          markMode: "stroke" as const,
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
          accentLight: memory ? "#B4541A" : "#2F6FDB",
          accentDark: memory ? "#F0A46B" : "#8DB4FF",
          secondaryAccent: "#168B78",
          markViewBox: "0 0 24 24",
          markPath: memory
            ? "M12 3a6 6 0 0 0-6 6c0 2.2 1.2 3.6 2 4.5V17h8v-3.5c.8-.9 2-2.3 2-4.5a6 6 0 0 0-6-6ZM9 21h6"
            : "M4 5h16v10H9l-5 4V5Zm5 5 2 2 4-4",
          markMode: "stroke" as const,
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
          accentLight: "#168B78",
          accentDark: "#75D5BE",
          secondaryAccent: "#6E56CF",
          markViewBox: "0 0 24 24",
          markPath: "M4 19h16M7 15v-4m5 4V5m5 10V8",
          markMode: "stroke" as const,
        };
      }
      if (manifest.kind === "document_translator") {
        const contract = await readJson<{
          id: string;
          version: string;
          display_name: string;
          description: string;
        }>(joinPath(root, sourcePath, manifest.entrypoint));
        if (contract.id !== manifest.id || contract.version !== manifest.version) {
          throw new Error(`${manifest.id}: document translator identity mismatch`);
        }
        return {
          ...shared,
          name: contract.display_name,
          vendor: manifest.publisher,
          summary: contract.description,
          accentLight: "#7A4B9A",
          accentDark: "#CFA8E8",
          secondaryAccent: "#168B78",
          markViewBox: "0 0 24 24",
          markPath:
            "M4 5h9M8.5 3v2M6 5c.5 4 3 7 6 8M11 5c-.5 4-3 7-7 8M13 21l4-10 4 10M14.5 17.5h5",
          markMode: "stroke" as const,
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
      const websiteAccent = WEBSITE_PROVIDER_ACCENTS[manifest.id];
      const accentLight = websiteAccent?.light ?? accent;
      const accentDark = websiteAccent?.dark ?? accent;

      return {
        ...shared,
        name: display.name,
        vendor: display.vendor,
        summary: display.summary,
        accentLight,
        accentDark,
        secondaryAccent: assertHexColor(
          display.secondary_accent,
          `${manifest.id} secondary accent`,
        ),
        markViewBox: display.mark_view_box,
        markPath: display.mark_path,
        markMode: "fill" as const,
        markFill: display.mark_fill,
        markGradient: display.mark_gradient,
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

function pluginMark(plugin: SitePlugin): string {
  const gradient = plugin.markGradient;
  let paint = plugin.markFill ?? "var(--plugin-accent)";
  let definitions = "";

  if (gradient) {
    const id = `plugin-gradient-${plugin.id}`;
    paint = `url(#${id})`;
    definitions = `<defs><linearGradient id="${escapeHtml(id)}" x1="${String(
      gradient.x1_percent,
    )}%" y1="${String(gradient.y1_percent)}%" x2="${String(
      gradient.x2_percent,
    )}%" y2="${String(gradient.y2_percent)}%">${gradient.stops
      .map(
        (stop) =>
          `<stop offset="${String(stop.offset_percent)}%" stop-color="${escapeHtml(
            assertHexColor(stop.color, `${plugin.id} gradient stop`),
          )}"></stop>`,
      )
      .join("")}</linearGradient></defs>`;
  }

  const path =
    plugin.markMode === "stroke"
      ? `<path d="${escapeHtml(
          plugin.markPath,
        )}" fill="none" stroke="var(--plugin-accent)" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"></path>`
      : `<path d="${escapeHtml(plugin.markPath)}" fill="${escapeHtml(paint)}"></path>`;

  return `<svg viewBox="${escapeHtml(plugin.markViewBox)}" role="img" aria-label="${escapeHtml(
    plugin.name,
  )} mark">${definitions}${path}</svg>`;
}

function pluginSourceUrl(plugin: SitePlugin): string {
  return `https://github.com/dravengarden/matrix/tree/main/${plugin.sourcePath
    .split("/")
    .map(encodeURIComponent)
    .join("/")}`;
}

export function renderPluginCards(plugins: SitePlugin[]): string {
  return plugins
    .map(
      (plugin, index) => `
            <article
              class="plugin-card reveal"
              data-plugin="${escapeHtml(plugin.id)}"
              data-kind="${escapeHtml(plugin.kind)}"
              style="--plugin-accent-light: ${escapeHtml(
                plugin.accentLight,
              )}; --plugin-accent-dark: ${escapeHtml(
                plugin.accentDark,
              )}; --plugin-secondary: ${escapeHtml(
                plugin.secondaryAccent,
              )}; --reveal-delay: ${String((index % 3) * 70)}ms"
            >
              <div class="plugin-card-topline">
                <span data-i18n="plugins.kind.${
                  PLUGIN_KINDS[plugin.kind].translation
                }">${escapeHtml(plugin.kindLabel)}</span>
                <span class="plugin-version">v${escapeHtml(plugin.version)}</span>
              </div>
              <div class="plugin-identity">
                <span class="plugin-mark">${pluginMark(plugin)}</span>
                <span>
                  <strong>${escapeHtml(plugin.name)}</strong>
                  <small>${escapeHtml(plugin.vendor)}</small>
                </span>
              </div>
              <p data-i18n="plugins.summary.${escapeHtml(plugin.id)}">${escapeHtml(
                plugin.summary,
              )}</p>
              <div class="plugin-card-footer">
                <a href="${escapeHtml(pluginSourceUrl(plugin))}"><code>${escapeHtml(
                  plugin.id,
                )}</code></a>
                <span><span data-i18n="plugins.component">component</span> ${escapeHtml(
                  plugin.componentRelease,
                )}</span>
              </div>
            </article>`,
    )
    .join("");
}

/** Render one filter per Plugin kind present in the catalog, with its count. */
export function renderPluginFilters(plugins: SitePlugin[]): string {
  const counts = new Map<PluginManifest["kind"], number>();
  for (const plugin of plugins) counts.set(plugin.kind, (counts.get(plugin.kind) ?? 0) + 1);
  const all = `<button type="button" data-filter="all" aria-pressed="true"><span data-i18n="plugins.filter.all">All</span> <small>${String(
    plugins.length,
  )}</small></button>`;
  const kinds = (Object.keys(PLUGIN_KINDS) as PluginManifest["kind"][])
    .filter((kind) => counts.has(kind))
    .map(
      (kind) =>
        `<button type="button" data-filter="${escapeHtml(kind)}" aria-pressed="false"><span data-i18n="plugins.filter.${
          PLUGIN_KINDS[kind].translation
        }">${escapeHtml(PLUGIN_KINDS[kind].filterLabel)}</span> <small>${String(
          counts.get(kind),
        )}</small></button>`,
    );
  return [all, ...kinds].join("\n              ");
}

interface ManifestExample {
  id: string;
  version: string;
  kind: string;
  entrypoint: string;
  component_release: string;
  components: { id: string; version: string }[];
}

/** Render the live Codex manifest so the example never drifts from the shipped release. */
export function renderManifestExample(manifest: ManifestExample): string {
  const field = (name: string, value: string) =>
    `  <b>"${escapeHtml(name)}"</b>: <em>"${escapeHtml(value)}"</em>,`;
  const shown = manifest.components.slice(0, 2);
  const hidden = manifest.components.length - shown.length;
  const components = shown.map(
    (component, index) =>
      `    <span>{</span> <b>"id"</b>: <em>"${escapeHtml(component.id)}"</em>, <b>"version"</b>: <em>"${escapeHtml(
        component.version,
      )}"</em> <span>}</span>${index < shown.length - 1 || hidden > 0 ? "," : ""}`,
  );
  if (hidden > 0) components.push(`    <i>… ${String(hidden)} more pinned components</i>`);
  return [
    "<span>{</span>",
    field("id", manifest.id),
    field("version", manifest.version),
    field("kind", manifest.kind),
    field("entrypoint", manifest.entrypoint),
    field("component_release", manifest.component_release),
    '  <b>"components"</b>: <span>[</span>',
    ...components,
    "  <span>]</span>",
    "<span>}</span>",
  ].join("\n");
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
        accent: plugin.accentLight,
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

export async function buildSite(root: string, requestedOutput = "site-dist"): Promise<string> {
  const output = validatedOutputPath(root, requestedOutput);
  const plugins = await loadSitePlugins(root);
  const agentCount = plugins.filter((plugin) => plugin.kind === "agent_provider").length;
  const codeCount = plugins.filter((plugin) => plugin.kind === "code_intelligence").length;
  const codexManifest = await readJson<ManifestExample>(
    joinPath(root, "plugins/codex/plugin.json"),
  );
  const template = await readFile(joinPath(root, "site/index.html"), "utf8");
  const brandMark = await readFile(joinPath(root, "site/assets/matrix-wordmark.svg"), "utf8");
  let brandIndex = 0;
  const html = template
    .replaceAll("{{BRAND_MARK}}", () =>
      brandMark.replaceAll("matrix-mark-", `matrix-mark-${++brandIndex}-`),
    )
    .replaceAll("{{PLUGIN_COUNT}}", String(plugins.length))
    .replaceAll("{{AGENT_PLUGIN_COUNT}}", String(agentCount))
    .replaceAll("{{CODE_PLUGIN_COUNT}}", String(codeCount))
    .replace("{{PLUGIN_FILTERS}}", renderPluginFilters(plugins))
    .replace("{{CODEX_MANIFEST}}", renderManifestExample(codexManifest))
    .replace("{{PLUGIN_CARDS}}", renderPluginCards(plugins));
  const catalog = renderPluginCatalog(plugins);
  const staticFiles = await Promise.all(
    ["styles.css", "site.js", "robots.txt", "sitemap.xml"].map(async (file) => ({
      file,
      content: await readFile(joinPath(root, `site/${file}`), "utf8"),
    })),
  );
  const assets = await Promise.all(
    REQUIRED_ASSETS.map(async ([source, destination]) => ({
      source,
      destination,
      content: await readFile(joinPath(root, source)),
    })),
  );

  if (/\{\{[A-Z_]+\}\}/u.test(html)) {
    throw new Error("website template still contains an unresolved placeholder");
  }

  assertPublicSiteContent("rendered website", html);
  assertGenericDemoMachineLabels(html);
  assertPublicSiteContent("Plugin catalog", catalog);
  for (const { file, content } of staticFiles) {
    assertPublicSiteContent(file, content);
  }
  for (const { source, content } of assets) {
    assertPublicSiteContent(source, content);
  }

  await rm(output, { recursive: true }).catch((error) => {
    if (!((error as { code?: string }).code === "ENOENT")) throw error;
  });
  await mkdir(joinPath(output, "assets"), { recursive: true });
  await writeFile(joinPath(output, "index.html"), html);
  await writeFile(joinPath(output, "404.html"), html);
  await writeFile(joinPath(output, ".nojekyll"), "");
  await writeFile(joinPath(output, "plugins.json"), catalog);

  for (const { file, content } of staticFiles) {
    await writeFile(joinPath(output, file), content);
  }
  for (const { destination, content } of assets) {
    await writeFile(joinPath(output, destination), content);
  }

  return output;
}

function parseOutputArgument(args: string[]): string {
  if (args.length === 0) return "site-dist";
  if (args.length === 2 && args[0] === "--out" && args[1]) return args[1];
  throw new Error("usage: bun site/build.ts [--out <directory>]");
}

if (import.meta.main) {
  const root = process.cwd();
  const output = await buildSite(root, parseOutputArgument(process.argv.slice(2)));
  console.log(`Matrix website built at ${output}`);
}
