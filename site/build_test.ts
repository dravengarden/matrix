import { dirname, join } from "node:path";
import { tmpdir } from "node:os";
import { mkdir, mkdtemp, readdir, readFile, rm, stat, writeFile } from "node:fs/promises";
import { test } from "bun:test";
import {
  assertPublicSiteContent,
  buildSite,
  loadSitePlugins,
  DIRECTIONS,
  renderPluginList,
  type SitePlugin,
} from "./build.ts";
import { COPY } from "./copy.ts";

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
  assertEquals(codex.accent, "#29252F", "Codex website accent");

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

test("the Plugin list escapes names and links each Plugin to its source", () => {
  const html = renderPluginList(
    [
      {
        id: "sample",
        version: "1.0.0",
        componentRelease: "1.0.0",
        publisher: "test",
        kind: "agent_provider",
        kindLabel: "Agent Provider",
        sourcePath: "plugins/sample",
        name: "Sample <script>",
        vendor: "Test",
        summary: "Test",
        accent: "#112233",
        secondaryAccent: "#445566",
      },
    ],
    COPY.zh,
  );
  assert(!html.includes("<script>"), "raw HTML must not reach the page");
  assert(html.includes("Sample &lt;script&gt;"), "Plugin name should be escaped");
  assert(
    html.includes('href="https://github.com/dravengarden/matrix/tree/main/plugins/sample"'),
    "source link",
  );
});

test("the READMEs lead with the same promise as the website and link to files that exist", async () => {
  const pages = {
    "README.md": {
      start:
        '<p align="right">\n  <strong>English</strong> · <a href="README.zh-CN.md">简体中文</a>\n</p>',
      copy: COPY.en,
    },
    "README.zh-CN.md": {
      start:
        '<p align="right">\n  <a href="README.md">English</a> · <strong>简体中文</strong>\n</p>',
      copy: COPY.zh,
    },
  };
  for (const [name, { start, copy }] of Object.entries(pages)) {
    const text = await readFile(`${ROOT}/${name}`, "utf8");
    assertPublicSiteContent(name, text);
    assert(text.startsWith(start), `${name} should begin with the language choice`);
    assert(text.includes(copy.headline), `${name} should carry the headline`);
    for (const [, target] of text.matchAll(/(?:\]\(|(?:href|src|srcset)=")([^)"#\s]+)/gu)) {
      if (target === undefined || target.startsWith("https://")) continue;
      await stat(`${ROOT}/${target}`);
    }
  }
  assertPublicSiteContent("CONTRIBUTING.md", await readFile(`${ROOT}/CONTRIBUTING.md`, "utf8"));
});

/** Files a page needs, relative to the page. Pages on GitHub are not included. */
function localTargets(html: string): string[] {
  return [...html.matchAll(/(?:href|src|srcset)="([^"]*)"/gu)]
    .map((match) => match[1] ?? "")
    .filter((target) => !target.startsWith("https://"));
}

test("both designs are complete pages without scripts or requests to other sites", async () => {
  const temporary = await mkdtemp(join(ROOT, ".matrix-site-test-"));
  try {
    const output = await buildSite(ROOT, `${temporary}/preview`, true);
    for (const direction of DIRECTIONS) {
      for (const [path, copy] of [
        ["index.html", COPY.en],
        ["zh/index.html", COPY.zh],
      ] as const) {
        const file = `${output}/${direction}/${path}`;
        const label = `${direction}/${path}`;
        const html = await readFile(file, "utf8");
        assert(!/<script|<iframe|\son[a-z]+=|\{\{/iu.test(html), `${label}: no script, no gap`);
        assert(
          !/(?:src|srcset)="(?:https?:)?\/\//u.test(html) &&
            !/<link rel="(?:stylesheet|preload|icon)"[^>]*href="https?:/u.test(html),
          `${label}: nothing is loaded from another site`,
        );
        assert(html.includes(`<html lang="${copy.lang}">`), `${label}: language`);
        assert(html.includes(`<h1>${copy.headline}</h1>`), `${label}: headline`);
        assertEquals((html.match(/<h1[ >]/gu) ?? []).length, 1, `${label}: h1 count`);
        assert(!/<img(?![^>]*\salt="[^"]+")/u.test(html), `${label}: every image has a text`);
        const ids = new Set([...html.matchAll(/\sid="([^"]+)"/gu)].map((match) => match[1]));
        for (const target of localTargets(html)) {
          if (target.startsWith("#")) {
            assert(ids.has(target.slice(1)), `${label}: ${target} exists`);
          } else {
            await stat(join(dirname(file), target));
          }
        }
      }
      const styles = await readFile(`${output}/${direction}/styles.css`, "utf8");
      assert(!/url\(["']?(?:https?:)?\/\/|@import/u.test(styles), `${direction}: local styles`);
      assert(styles.includes("prefers-color-scheme: dark"), `${direction}: dark colours`);
      assert(styles.includes("prefers-reduced-motion"), `${direction}: reduced motion`);
    }
  } finally {
    await rm(temporary, { recursive: true });
  }
});

test("website build produces a complete self-contained Pages artifact", async () => {
  const temporary = await mkdtemp(join(ROOT, ".matrix-site-test-"));
  try {
    const output = await buildSite(ROOT, `${temporary}/site-dist`);
    const names = (await readdir(output)).sort();
    assertEquals(
      names.join(" "),
      ".nojekyll 404.html assets index.html plugins.json robots.txt sitemap.xml styles.css zh",
      "published files",
    );
    const catalog = JSON.parse(await readFile(`${output}/plugins.json`, "utf8")) as unknown[];
    assertEquals(catalog.length, (await loadSitePlugins(ROOT)).length, "catalog count");
    const notFound = await readFile(`${output}/404.html`, "utf8");
    for (const target of localTargets(notFound)) {
      assert(target.startsWith("#") || target.startsWith("/matrix/"), `404 link ${target}`);
    }
    for (const asset of await readdir(`${output}/assets`)) {
      assert(!asset.startsWith("matrix-hero"), "retired artwork is not published");
    }
  } finally {
    await rm(temporary, { recursive: true });
  }
});

for (const unsafe of ["", ".", "../outside"]) {
  test(`website build refuses the output path "${unsafe}"`, async () => {
    let refused = false;
    try {
      await buildSite(ROOT, unsafe);
    } catch (error) {
      refused = error instanceof Error && error.message.includes("unsafe website output path");
    }
    assert(refused, "must refuse before it deletes anything");
  });
}
