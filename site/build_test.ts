import { join } from "node:path";
import { tmpdir } from "node:os";
import { mkdir, mkdtemp, readdir, readFile, rm, stat, writeFile } from "node:fs/promises";
import { test } from "bun:test";
import {
  assertPublicSiteContent,
  buildSite,
  loadSitePlugins,
  renderPluginCards,
  type SitePlugin,
} from "./build.ts";

const ROOT = decodeURIComponent(new URL("..", import.meta.url).pathname).replace(/\/$/u, "");

function assert(condition: unknown, message: string): asserts condition {
  if (!condition) throw new Error(message);
}

function assertEquals<T>(actual: T, expected: T, message: string): void {
  if (actual !== expected) {
    throw new Error(`${message}: expected ${String(expected)}, got ${String(actual)}`);
  }
}

test("website catalog follows every first-party Plugin manifest", async () => {
  const plugins = await loadSitePlugins(ROOT);
  const manifests: Array<{
    id: string;
    version: string;
    component_release: string;
    kind: SitePlugin["kind"];
  }> = [];

  for (const source of ["plugins", "examples/authentication"]) {
    for (const entry of await readdir(`${ROOT}/${source}`, { withFileTypes: true })) {
      if (!entry.isDirectory()) continue;
      try {
        manifests.push(
          JSON.parse(await readFile(`${ROOT}/${source}/${entry.name}/plugin.json`, "utf8")),
        );
      } catch (error) {
        if (!((error as { code?: string }).code === "ENOENT")) throw error;
      }
    }
  }

  assertEquals(plugins.length, manifests.length, "every first-party Plugin should appear");
  assertEquals(
    plugins.filter((plugin) => plugin.kind === "agent_provider").length,
    manifests.filter((manifest) => manifest.kind === "agent_provider").length,
    "Agent Provider count",
  );
  assertEquals(
    plugins.filter((plugin) => plugin.kind === "code_intelligence").length,
    manifests.filter((manifest) => manifest.kind === "code_intelligence").length,
    "code-intelligence Plugin count",
  );
  assertEquals(
    plugins.filter((plugin) => plugin.kind === "authentication_provider").length,
    manifests.filter((manifest) => manifest.kind === "authentication_provider").length,
    "authentication Plugin count",
  );
  assertEquals(
    plugins.filter((plugin) => plugin.kind === "telemetry_backend").length,
    manifests.filter((manifest) => manifest.kind === "telemetry_backend").length,
    "telemetry Plugin count",
  );

  const currentFirstParty = [
    "codex",
    "claude-code",
    "grok",
    "codex-deepseek",
    "claude-deepseek",
    "deepseek-harness",
    "zed",
    "better-auth",
    "passkey",
    "password",
    "google",
    "apple",
    "github",
    "zion",
    "review",
  ];
  for (const id of currentFirstParty) {
    assert(
      plugins.some((plugin) => plugin.id === id),
      `${id} should remain in the first-party catalog`,
    );
  }

  assert(
    !plugins.some((plugin) => plugin.id === "matrix"),
    "retired memory Plugin must not be advertised",
  );
  const codex = plugins.find((plugin) => plugin.id === "codex");
  assert(codex, "Codex should remain in the website catalog");
  assertEquals(codex.accentLight, "#29252F", "Codex light website accent");
  assertEquals(codex.accentDark, "#F0ECF8", "Codex dark website accent");

  assertEquals(
    [...plugins]
      .map((plugin) => plugin.id)
      .sort()
      .join(","),
    manifests
      .map((manifest) => manifest.id)
      .sort()
      .join(","),
    "website and source Plugin identities",
  );

  for (const plugin of plugins) {
    const manifest = manifests.find((candidate) => candidate.id === plugin.id);
    assert(manifest, `${plugin.id} source manifest should exist`);
    assertEquals(plugin.version, manifest.version, `${plugin.id} version`);
    assertEquals(
      plugin.componentRelease,
      manifest.component_release,
      `${plugin.id} component release`,
    );
  }
});

test("website does not ship the retired telemetry example", async () => {
  const plugins = await loadSitePlugins(ROOT);
  assert(!plugins.some((plugin) => plugin.id === "victoria"), "retired example is absent");
});

test("website routes repository and normative contract links to Matrix", async () => {
  const html = await readFile(`${ROOT}/site/index.html`, "utf8");
  assert(
    html.includes('href="https://github.com/dravengarden/matrix/blob/main/specs/README.md"'),
    "the platform contract links to Living Specs",
  );
  assert(!html.includes("github.com/dravengarden/cowboy"), "no stale repository links");
  assert(
    html.includes("cd matrix &amp;&amp; nix develop"),
    "the clone example uses the current repository directory",
  );
});

test("website explains telemetry activation, routing, and privacy", async () => {
  const html = await readFile(`${ROOT}/site/index.html`, "utf8");
  const start = html.indexOf('<aside class="telemetry-guide');
  assert(start >= 0, "telemetry has a discoverable explanation");
  const guide = html.slice(start, html.indexOf("</aside>", start));
  for (const phrase of [
    'id="telemetry"',
    "private local SQLite segments",
    "local Clio diagnostics",
    "<dt>Logs</dt>",
    "<dt>Metrics</dt>",
    "<dt>Traces</dt>",
    "exact version and digest",
    "private telemetry.json",
    "Installation alone sends nothing",
    "standard OTLP/HTTP protobuf",
    "does not install external services",
    "Each signal can be disabled independently",
    "older local files are not replayed",
    "docs/telemetry-plugins.md",
  ]) {
    assert(guide.includes(phrase), `telemetry explanation must include ${phrase}`);
  }
});

for (const failure of ["duplicate", "unknown kind"] as const) {
  test(`website catalog rejects ${failure} across source roots`, async () => {
    const temporary = await mkdtemp(join(tmpdir(), "matrix-site-catalog-"));
    try {
      await mkdir(`${temporary}/plugins/zed`, { recursive: true });
      await mkdir(`${temporary}/examples/authentication`, { recursive: true });
      await mkdir(`${temporary}/examples/authentication/fixture`, {
        recursive: true,
      });
      const zed = JSON.parse(await readFile(`${ROOT}/plugins/zed/plugin.json`, "utf8"));
      const fixture = JSON.parse(
        await readFile(`${ROOT}/examples/authentication/better-auth/plugin.json`, "utf8"),
      );
      if (failure === "duplicate") fixture.id = zed.id;
      else fixture.kind = "future_kind";
      await writeFile(`${temporary}/plugins/zed/plugin.json`, JSON.stringify(zed));
      await writeFile(
        `${temporary}/examples/authentication/fixture/plugin.json`,
        JSON.stringify(fixture),
      );
      let rejected = false;
      try {
        await loadSitePlugins(temporary);
      } catch (error) {
        rejected =
          error instanceof Error &&
          error.message.includes(
            failure === "duplicate"
              ? "duplicate website Plugin identity"
              : "unsupported website Plugin kind",
          );
      }
      assert(rejected, `${failure} must not produce a misleading catalog`);
    } finally {
      await rm(temporary, { recursive: true });
    }
  });
}

test("website authentication has its own category, Better Auth card, and guide", async () => {
  const plugins = await loadSitePlugins(ROOT);
  const authPlugins = plugins.filter((plugin) => plugin.kind === "authentication_provider");
  assertEquals(authPlugins.length, 5, "all five authentication plugins should appear");

  const betterAuth = authPlugins.find((plugin) => plugin.id === "better-auth");
  assert(betterAuth, "Better Auth must appear in the public catalog");
  assertEquals(betterAuth.kindLabel, "Authentication", "Better Auth category label");
  assertEquals(betterAuth.sourcePath, "examples/authentication/better-auth", "canonical source");
  const cardHtml = renderPluginCards([betterAuth]);
  assert(cardHtml.includes('data-kind="authentication_provider"'), "auth filter identity");
  assert(cardHtml.includes('data-i18n="plugins.kind.authentication"'), "auth translation key");
  assert(
    cardHtml.includes(
      'href="https://github.com/dravengarden/matrix/tree/main/examples/authentication/better-auth"',
    ),
    "Better Auth card links directly to its source directory",
  );

  const html = await readFile(`${ROOT}/site/index.html`, "utf8");
  const start = html.indexOf('<aside class="auth-guide');
  assert(start >= 0, "authentication has a discoverable explanation");
  const guide = html.slice(start, html.indexOf("</aside>", start));
  for (const phrase of [
    'id="authentication"',
    "Better Auth",
    "Password &amp; Passkeys",
    "Google, Apple &amp; OIDC",
    "private_key_jwt Ed25519",
    "RFC 9207 iss",
    "Back-Channel Logout",
    "MATRIX_AUTH_CONFIG",
    "examples/authentication/README.md",
    "examples/authentication/better-auth/README.md",
  ]) {
    assert(guide.includes(phrase), `authentication explanation must include ${phrase}`);
  }
});

test("website deployment watches authentication and telemetry Plugin updates", async () => {
  const workflow = await readFile(`${ROOT}/.github/workflows/website.yml`, "utf8");
  for (const source of [
    "plugins/*/plugin.json",
    "plugins/*/provider.json",
    "examples/authentication/*/plugin.json",
    "examples/authentication/*/authentication.json",
    "examples/telemetry/*/plugin.json",
    "examples/telemetry/*/telemetry.json",
  ]) {
    assert(workflow.includes(`- "${source}"`), `Pages must rebuild when ${source} changes`);
  }
});

test("website Plugin cards escape manifest presentation text", () => {
  const plugin: SitePlugin = {
    id: "sample",
    version: "1.0.0",
    componentRelease: "1.0.0",
    publisher: "test",
    kind: "agent_provider",
    kindLabel: "Agent Provider",
    sourcePath: "plugins/sample",
    name: "Sample <script>",
    vendor: "Test & Co.",
    summary: 'Safe "summary"',
    accentLight: "#112233",
    accentDark: "#AABBCC",
    secondaryAccent: "#445566",
    markViewBox: "0 0 24 24",
    markPath: "M0 0h24v24H0z",
    markMode: "fill",
  };

  const html = renderPluginCards([plugin]);
  assert(!html.includes("Sample <script>"), "raw HTML must not reach Plugin cards");
  assert(html.includes("Sample &lt;script&gt;"), "Plugin name should be escaped");
  assert(html.includes("Test &amp; Co."), "Plugin vendor should be escaped");
  assert(html.includes("Safe &quot;summary&quot;"), "Plugin summary should be escaped");
});

test("website privacy guard rejects deployment-specific content", () => {
  for (const sample of [
    "/home/example/project",
    "/mnt/work/project",
    "10.23.45.67",
    "owner@example.com",
  ]) {
    let rejected = false;
    try {
      assertPublicSiteContent("test fixture", sample);
    } catch (error) {
      rejected = error instanceof Error && error.message.includes("contains");
    }
    assert(rejected, `${sample} should be rejected from the public site`);
  }

  assertPublicSiteContent(
    "generic product demo",
    "Machine 01 connects through the public Matrix control plane",
  );
});

test("repository landing pages use only privacy-safe product artwork", async () => {
  const readme = await readFile(ROOT + "/README.md", "utf8");
  const readmeZhCn = await readFile(ROOT + "/README.zh-CN.md", "utf8");
  const contributing = await readFile(ROOT + "/CONTRIBUTING.md", "utf8");
  const architecture = await readFile(ROOT + "/docs/architecture/multi-machine.svg", "utf8");

  assertPublicSiteContent("README.md", readme);
  assertPublicSiteContent("README.zh-CN.md", readmeZhCn);
  assertPublicSiteContent("CONTRIBUTING.md", contributing);
  assert(
    readme.startsWith(
      '<p align="right">\n  <strong>English</strong> · <a href="README.zh-CN.md">简体中文</a>\n</p>',
    ) &&
      readmeZhCn.startsWith(
        '<p align="right">\n  <a href="README.md">English</a> · <strong>简体中文</strong>\n</p>',
      ),
    "repository landing pages should begin with reciprocal language choices and default to English",
  );
  assert(
    readme.includes("site/assets/matrix-readme-mark.svg") &&
      readme.includes("site/assets/matrix-remote-topology-light-v3.webp") &&
      readme.includes("site/assets/matrix-remote-topology-dark-v4.webp") &&
      readme.includes("site/assets/matrix-desktop-surface-light-v2.webp") &&
      readme.includes("site/assets/matrix-desktop-surface-dark-v3.webp") &&
      readme.includes("site/assets/matrix-mobile-light-v2.webp") &&
      readme.includes("site/assets/matrix-mobile-dark-v3.webp") &&
      !readme.includes("docs/screenshots/"),
    "repository landing page should use the abstract public artwork instead of private product captures",
  );
  for (const asset of [
    "site/assets/matrix-readme-mark.svg",
    "site/assets/matrix-remote-topology-light-v3.webp",
    "site/assets/matrix-remote-topology-dark-v4.webp",
    "site/assets/matrix-desktop-surface-light-v2.webp",
    "site/assets/matrix-desktop-surface-dark-v3.webp",
    "site/assets/matrix-mobile-light-v2.webp",
    "site/assets/matrix-mobile-dark-v3.webp",
  ]) {
    assert(readmeZhCn.includes(asset), `Chinese repository landing page should share ${asset}`);
  }
  const productSurfaces = readme.slice(
    readme.indexOf("## Product surfaces"),
    readme.indexOf("## Plugin ecosystem"),
  );
  assert(
    productSurfaces.includes("### Desktop — keyboard first") &&
      productSurfaces.includes("### Mobile — touch first") &&
      !productSurfaces.includes("<table>"),
    "product surfaces should stay readable as a single column on narrow GitHub layouts",
  );
  for (const section of [
    "## Why Matrix",
    "## Quick start",
    "## Architecture",
    "## Plugin ecosystem",
    "## Safety and ownership",
    "## Project status",
    "## Contributing",
  ]) {
    assert(readme.includes(section), `repository landing page should include ${section}`);
  }
  for (const section of [
    "## 为什么选择 Matrix",
    "## 快速开始",
    "## 架构",
    "## 插件生态",
    "## 安全与所有权",
    "## 项目状态",
    "## 参与贡献",
  ]) {
    assert(
      readmeZhCn.includes(section),
      `Chinese repository landing page should include ${section}`,
    );
  }
  assert(
    architecture.includes("YOUR SELF-HOSTED CONTROL PLANE") &&
      architecture.includes("MACHINE-OWNED EXECUTION") &&
      architecture.includes("outbound WSS · local UDS") &&
      (architecture.match(/MACHINE 0[1-3]/gu) ?? []).length === 3 &&
      !architecture.includes("<circle"),
    "architecture artwork should explain the ownership boundaries without ornamental endpoint circles",
  );
});

test("website build produces a complete self-contained Pages artifact", async () => {
  const temporary = await mkdtemp(join(ROOT, ".matrix-site-test-"));
  const output = `${temporary}/site-dist`;

  try {
    await buildSite(ROOT, output);
    const html = await readFile(`${output}/index.html`, "utf8");
    const notFound = await readFile(`${output}/404.html`, "utf8");
    const catalog = JSON.parse(await readFile(`${output}/plugins.json`, "utf8")) as Array<{
      id: string;
      kind: string;
      source_url: string;
    }>;
    const styles = await readFile(`${output}/styles.css`, "utf8");
    const script = await readFile(`${output}/site.js`, "utf8");

    assertEquals(notFound, html, "404 fallback should keep the single-page site usable");
    assertEquals(
      catalog.length,
      (await loadSitePlugins(ROOT)).length,
      "published Plugin catalog count",
    );
    assert(
      !catalog.some((plugin) => plugin.id === "victoria"),
      "published JSON excludes the retired example",
    );
    assert(
      html.includes(`>All</span> <small>${String(catalog.length)}</small></button>`),
      "all-filter count includes every shipped Plugin",
    );
    for (const kind of new Set(catalog.map((plugin) => plugin.kind))) {
      const count = catalog.filter((plugin) => plugin.kind === kind).length;
      assert(
        new RegExp(`data-filter="${kind}"[^>]*>.*?<small>${String(count)}</small>`, "u").test(html),
        `${kind} Plugins must have a selectable filter with their count`,
      );
    }
    const codexManifest = JSON.parse(await readFile(`${ROOT}/plugins/codex/plugin.json`, "utf8"));
    assert(
      html.includes(`<b>"version"</b>: <em>"${codexManifest.version}"</em>`) &&
        html.includes(`<em>"${codexManifest.component_release}"</em>`),
      "manifest example must track the shipped Codex release",
    );
    assert(
      html.includes('<span class="prompt" data-copy-exclude>$ </span>') &&
        script.includes('querySelectorAll("[data-copy-exclude]")'),
      "quick-start copy must exclude prompts and sample output",
    );
    assert(html.includes("Antigravity, Grok, and DeepSeek"), "hero must name every Agent family");
    assert(
      html.includes('data-filter="authentication_provider"'),
      "authentication must have a selectable filter",
    );
    assert(
      !html.includes('data-filter="telemetry_backend"'),
      "empty telemetry category does not have a filter",
    );
    assert(!/\{\{[A-Z_]+\}\}/u.test(html), "all template placeholders should resolve");
    assertEquals((html.match(/<h1[ >]/gu) ?? []).length, 1, "document h1 count");
    assert(html.includes('href="#main"'), "document should include a skip link");
    assert(html.includes('id="plugin-filter-status"'), "Plugin filter should announce results");
    assert(
      html.includes('src="assets/matrix-hero-devices-light.webp"'),
      "hero should use one privacy-safe Desktop and Phone composition",
    );
    assert(
      !html.includes('class="hero-client-ports"') &&
        !html.includes('class="control-hub-ports"') &&
        !html.includes('class="control-machine-ports"') &&
        (html.match(/class="control-machine-route"/gu) ?? []).length === 3 &&
        html.includes('d="M270 72 C270 96 285 108 300 120"') &&
        html.includes('d="M554 108 C554 118 378 108 300 120"') &&
        styles.includes("top: -108px") &&
        styles.includes("height: 124px"),
      "hero wiring should start at both client component edges, connect to one Hub, and branch to three Machines without ornamental endpoint circles",
    );
    assert(
      !html.includes('src="assets/matrix-brand-mark.png"') &&
        (html.match(/class="brand-icon"/gu) ?? []).length === 2 &&
        html.includes('class="matrix-chassis"') &&
        html.includes('class="matrix-rain"') &&
        html.includes('fill="url(#matrix-mark-1-rim)"') &&
        html.includes('fill="url(#matrix-mark-2-rim)"') &&
        !styles.includes(".brand-crown {") &&
        !styles.includes(".brand-brim {") &&
        (html.match(/class="brand-icon-stage"/gu) ?? []).length === 2,
      "wordmarks should show the approved Matrix Mini-Console icon with unique SVG ids",
    );
    assert(
      styles.includes("--canvas: #0d1110") &&
        styles.includes("--primary: #3ecf97") &&
        styles.includes("--secondary: #6ee7b7") &&
        styles.includes("--brand-mint: #6ee7b7") &&
        !styles.includes("filter: var(--brand-filter-rest)") &&
        !styles.includes("@keyframes brand-color-breathe"),
      "brand colors remain faithful to the Matrix theme in light and dark modes",
    );
    const controlGroupStart = html.indexOf('<div class="nav-actions"');
    const navToggleStart = html.indexOf('class="nav-toggle"');
    const preferencesToggleStart = html.indexOf('class="preferences-toggle"');
    assert(
      controlGroupStart >= 0 &&
        navToggleStart > controlGroupStart &&
        preferencesToggleStart > navToggleStart,
      "mobile navigation and preferences should share one compact control group",
    );
    assert(
      html.includes('class="menu-icon-bars"') &&
        html.includes('class="menu-icon-close"') &&
        styles.includes('.nav-toggle[aria-expanded="true"] .menu-icon-close') &&
        styles.includes('.nav-toggle[aria-expanded="true"] .menu-icon-bars') &&
        !styles.includes("menu-icon-top") &&
        !styles.includes("menu-icon-bottom"),
      "mobile navigation should swap complete centered menu and close glyphs instead of rotating clipped line fragments",
    );
    assert(
      html.includes('class="site-navigation-github"'),
      "mobile navigation should retain the GitHub destination outside the header controls",
    );
    assert(
      (html.match(/data-theme-choice=/gu) ?? []).length === 3 &&
        html.includes('data-theme-choice="system"') &&
        html.includes('data-theme-choice="light"') &&
        html.includes('data-theme-choice="dark"') &&
        (html.match(/class="theme-choice-icon"/gu) ?? []).length === 3 &&
        !html.includes("theme-choice-mark") &&
        styles.includes('.preference-options button[aria-pressed="true"]') &&
        script.includes('colorSchemeQuery.addEventListener?.("change"'),
      "appearance preferences should offer compact icon-led System, Light, and Dark modes",
    );
    assert(
      html.includes('data-language="en"') &&
        html.includes('data-language-choice="en"') &&
        html.includes('data-language-choice="zh"') &&
        script.includes('localStorage.setItem("matrix-site-language"') &&
        script.includes('"preferences.title": "偏好设置"'),
      "English should remain the default while the complete site supports Chinese",
    );
    const translationKeys = new Set(
      [...html.matchAll(/data-i18n(?:-(?:aria-label|alt|content))?="([^"]+)"/gu)].map(
        (match) => match[1],
      ),
    );
    for (const key of translationKeys) {
      assert(script.includes(`"${key}":`), `Chinese translation should cover ${key}`);
    }
    for (const machine of ["01", "02", "03"]) {
      assert(
        html.includes(`Machine ${machine}</span>`),
        `hero should include generic demo Machine ${machine}`,
      );
    }
    assert(
      !html.includes("Machine 04</span>") &&
        !html.includes("Machine 05</span>") &&
        (html.match(/data-demo-machine=/gu) ?? []).length === 6 &&
        (html.match(/control-machine-multi/gu) ?? []).length === 3 &&
        (html.match(/machine-chassis-mac/gu) ?? []).length === 2 &&
        (html.match(/machine-chassis-workstation/gu) ?? []).length === 2 &&
        (html.match(/machine-chassis-server/gu) ?? []).length === 2 &&
        html.includes('data-agent-provider="codex"') &&
        html.includes('data-agent-provider="claude-code"') &&
        html.includes('data-agent-provider="deepseek"') &&
        html.includes('data-agent-provider="grok"') &&
        html.includes('data-agent-provider="custom"'),
      "hero should stay at three generic Machines while demonstrating multiple Agents on every Machine",
    );
    assert(
      html.includes('class="hero-client-wiring"') &&
        html.includes("M270 72 C270 96 285 108 300 120") &&
        html.includes("M554 108 C554 118 378 108 300 120") &&
        !html.includes('<circle cx="270" cy="72"') &&
        !html.includes('<circle cx="554" cy="108"') &&
        !html.includes('<circle cx="300" cy="120"') &&
        html.includes('class="control-hub-node"') &&
        html.includes('class="control-fleet-wiring"') &&
        (html.match(/class="control-machine-route"/gu) ?? []).length === 3 &&
        html.includes("M252 0C252 16 100 12 100 30") &&
        html.includes("M300 0V30") &&
        html.includes("M348 0C348 16 500 12 500 30") &&
        !html.includes("M100 24H500") &&
        html.includes("seq · route · replay") &&
        html.includes("<b>3M</b>") &&
        html.includes("<b>6A</b>") &&
        !html.includes("control-machine-add") &&
        !html.includes("control-fleet-wiring-mobile"),
      "hero should connect Desktop and Mobile through one Hub with one explicit route per Machine",
    );
    assert(
      html.includes('<article data-demo-machine="Machine 03">') &&
        html.includes('<small class="topology-machine-platform">Linux · server</small>') &&
        html.includes('class="topology-machine-agents"') &&
        !html.includes('data-i18n="topology.connectNext"'),
      "architecture topology should depict three generic macOS and Linux Machines without a fake action",
    );
    assert(
      html.includes('id="safety"') && html.includes("Fail-closed"),
      "website should present safety as a core product property",
    );
    assert(
      !html.includes("floating-provider"),
      "hero should use one adaptive control dock instead of floating Provider cards",
    );
    assert(
      html.includes('src="assets/matrix-mobile-light.webp"'),
      "mobile surface should use the privacy-safe Matrix illustration",
    );
    assert(
      html.includes('class="keyboard-promise"') &&
        html.includes("Keyboard controls everything") &&
        !html.includes("Example Matrix desktop commands"),
      "Desktop should present one Vim-like keyboard promise without shortcut trivia",
    );
    assert(
      (html.match(/class="lifecycle-icon-surface"/gu) ?? []).length === 2 &&
        html.includes('class="lifecycle-icon lifecycle-sign" aria-hidden="true"') &&
        html.includes('class="lifecycle-icon lifecycle-run" aria-hidden="true"') &&
        styles.includes(".lifecycle-icon > svg") &&
        !styles.includes(".lifecycle-sign::after") &&
        !styles.includes(".lifecycle-run::after"),
      "Sign and Run should use stable single-SVG lifecycle marks instead of offset CSS fragments",
    );
    assert(
      styles.includes("--codex-accent: #29252f") &&
        styles.includes("--codex-accent: #f0ecf8") &&
        styles.includes("--node-accent: var(--codex-accent)") &&
        styles.includes(".control-agent-codex {\n  color: var(--codex-accent);") &&
        !styles.includes("#4f6bed"),
      "every named Codex surface should use the neutral OpenAI palette instead of blue",
    );
    assert(
      html.includes('class="markdown-composer"') &&
        (html.match(/class="markdown-line /gu) ?? []).length === 6 &&
        html.includes("##</i><span>Ship the signed release") &&
        html.includes("− [x]</i><span>verify pinned plugins") &&
        html.includes("`just site-check`") &&
        html.includes("&gt;</i><span>Keep every Machine online") &&
        styles.includes("@keyframes markdown-compose") &&
        styles.includes("@keyframes markdown-caret-blink") &&
        styles.includes(".desktop-surface.is-visible .markdown-line"),
      "Desktop artwork should compose several readable Markdown forms when it enters view",
    );
    assert(
      html.includes('class="topology-wiring"') &&
        html.includes('class="topology-hub-core"') &&
        html.includes("HTTPS · WebSocket") &&
        html.includes("UDS · outbound WSS") &&
        !html.includes('class="topology-brand-icon"') &&
        !html.includes('class="topology-halo"'),
      "architecture topology should explain real transport and Hub semantics without repeating the logo",
    );
    assert(
      html.includes("Self-hosted remote Agent IDE") &&
        html.includes('One workspace.</span></em><br><span data-i18n="hero.hosted">Self-hosted.') &&
        html.includes("Self-host Matrix on your infrastructure") &&
        script.includes('"hero.hosted":') &&
        script.includes('"hero.ownership":'),
      "hero should make Matrix's self-hosted single-instance ownership explicit",
    );
    assert(
      html.includes('class="back-to-top" href="#top"') &&
        script.includes('backToTop?.addEventListener("click"') &&
        script.includes("function updateBackToTop()") &&
        script.includes('classList.toggle("is-visible", visible)') &&
        script.includes("globalThis.scrollTo({") &&
        styles.includes(".js .back-to-top.is-visible") &&
        styles.includes("env(safe-area-inset-bottom") &&
        styles.includes("@media (display-mode: standalone)"),
      "the floating return-to-top control should reveal after scrolling and avoid mobile browser chrome",
    );
    assert(
      html.includes('href="assets/matrix-tab-icon.svg" type="image/svg+xml" sizes="any"') &&
        html.includes('href="assets/matrix-tab-icon.ico" sizes="16x16 32x32 48x48"'),
      "browser tabs use transparent scalable marks with explicit raster fallbacks",
    );
    assert(
      !html.includes("cowboy-desktop.webp") && !html.includes("cowboy-ios-agent.webp"),
      "published HTML should not expose real product captures",
    );
    assert(
      !styles.includes("filter: invert(") &&
        (html.match(/data-theme-art-dark/gu) ?? []).length === 3 &&
        script.includes('theme === "dark" ? "all" : "not all"'),
      "product illustrations should respond to the selected theme",
    );
    assert(
      html.includes("document.documentElement.style.backgroundColor") &&
        html.includes('let initialThemeMode = "system"') &&
        html.includes('matchMedia("(prefers-color-scheme: dark)")') &&
        html.indexOf("document.documentElement.style.backgroundColor") <
          html.indexOf('<link rel="stylesheet"') &&
        script.includes("root.style.backgroundColor = canvas") &&
        script.includes('document.body?.style.setProperty("background-color", canvas)') &&
        styles.includes(
          ".site-header {\n    background: var(--canvas);\n    backdrop-filter: none;",
        ),
      "selected theme should color the browser edge before and after first paint",
    );

    for (const asset of [
      "matrix-hero-devices-light.webp",
      "matrix-brand-mark.png",
      "matrix-tab-icon-16.png",
      "matrix-tab-icon-32.png",
      "matrix-tab-icon.ico",
      "matrix-themes-preview.svg",
      "matrix-desktop-surface-light.webp",
      "matrix-mobile-light.webp",
    ]) {
      const info = await stat(`${output}/assets/${asset}`);
      assert(info.size < 100_000, `${asset} should remain lightweight`);
    }

    for (const plugin of catalog) {
      assert(html.includes(`data-plugin="${plugin.id}"`), `${plugin.id} card should be rendered`);
      assert(
        html.includes(`href="${plugin.source_url}"`),
        `${plugin.id} source link matches the public catalog`,
      );
    }

    const references = html.matchAll(/(?:src|href)="([^"#]+)"/gu);
    for (const match of references) {
      const reference = match[1];
      if (/^(?:https?:|mailto:)/u.test(reference)) continue;
      const path = reference.replace(/^\.\//u, "");
      const info = await stat(`${output}/${path}`);
      assert(info.isFile(), `${reference} should resolve to a built file`);
    }
  } finally {
    await rm(temporary, { recursive: true });
  }
});

test("website build cannot remove a directory outside the repository", async () => {
  let rejected = false;

  try {
    await buildSite(ROOT, "../outside-matrix-site");
  } catch (error) {
    rejected =
      error instanceof Error && error.message.includes("refusing unsafe website output path");
  }

  assert(rejected, "an output path outside the repository should be rejected");
});
