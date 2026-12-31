import { join } from "node:path";
import { tmpdir } from "node:os";
import { mkdir, mkdtemp, readdir, readFile, rm, symlink, writeFile } from "node:fs/promises";
import { test } from "bun:test";
import { assertMatch, assertNotEquals, assertEquals } from "./test-assert.ts";
import { Command } from "./lib/command.ts";
import { copyImmutable, copyImmutableText, sha256 } from "./immutable-publication.ts";
import { PLUGIN_PACKAGE_EXTENSION } from "./publish-plugin-release.ts";

async function fixture(run: (root: string) => Promise<void>) {
  const root = await mkdtemp(join(tmpdir(), "cowboy-publication-test-"));
  try {
    await run(root);
    for (const entry of await readdir(root, { withFileTypes: true })) {
      if (entry.name.startsWith(".cowboy-publication-")) {
        throw new Error("publication leaked a temporary file");
      }
    }
  } finally {
    await rm(root, { recursive: true });
  }
}

async function rejects(run: () => Promise<void>) {
  try {
    await run();
  } catch {
    return;
  }
  throw new Error("immutable publication unexpectedly succeeded");
}

test("immutable files and text allow identical retries only", () =>
  fixture(async (root) => {
    const source = `${root}/source`;
    const target = `${root}/target`;
    await writeFile(source, "original");
    await copyImmutable(source, target);
    await copyImmutable(source, target);
    await copyImmutableText("original", target);
    await writeFile(source, "replacement");
    await rejects(() => copyImmutable(source, target));
    await rejects(() => copyImmutableText("replacement", target));
    if (await readFile(target, "utf8") !== "original") {
      throw new Error("retry replaced immutable bytes");
    }
  }));

test("simultaneous different publications cannot overwrite the winner", () =>
  fixture(async (root) => {
    const target = `${root}/target`;
    const attempts = await Promise.allSettled(
      Array.from(
        { length: 24 },
        (_, index) => copyImmutableText(`candidate-${index}`, target),
      ),
    );
    const winners = attempts.flatMap((result, index) =>
      result.status === "fulfilled" ? [index] : []
    );
    if (winners.length !== 1) {
      throw new Error("more than one release committed");
    }
    if (await readFile(target, "utf8") !== `candidate-${winners[0]}`) {
      throw new Error("publication race replaced the winner");
    }
  }));

test("simultaneous identical file publications are idempotent", () =>
  fixture(async (root) => {
    const source = `${root}/source`;
    await writeFile(source, "same release");
    await Promise.all(
      Array.from({ length: 12 }, () => copyImmutable(source, `${root}/target`)),
    );
    if (await readFile(`${root}/target`, "utf8") !== "same release") {
      throw new Error("publication race corrupted the release");
    }
  }));

test("publication rejects source and target symlinks even for identical bytes", () =>
  fixture(async (root) => {
    const source = `${root}/source`;
    const link = `${root}/link`;
    await writeFile(source, "original");
    await symlink(source, link);
    await rejects(() => copyImmutable(source, link));
    await rejects(() => copyImmutableText("original", link));
    await rejects(() => copyImmutable(link, `${root}/target`));
    await rejects(() => copyImmutableText("data", source + "/child"));
    if (await readFile(source, "utf8") !== "original") {
      throw new Error("publication followed a symlink");
    }
  }));

test("a historically signed Matrix package cannot be published", () =>
  fixture(async (root) => {
    const source = join(import.meta.dir, "../components/plugin-sdk/testdata/retired-matrix");
    const catalog = join(root, "catalog");
    const child = await new Command(process.execPath, { args: [
      "tools/publish-plugin-release.ts",
      "matrix",
      catalog,
      join(source, "publisher.pub"),
      source,
    ] }).output();
    assertNotEquals(child.code, 0);
    assertMatch(new TextDecoder().decode(child.stderr), /use Zion instead/);
    assertEquals(await readdir(root), []);
  }));

test("a historically signed Zion package with obsolete tools cannot be published", () =>
  fixture(async (root) => {
    const source = join(import.meta.dir, "fixtures/obsolete-zion");
    const catalog = join(root, "catalog");
    const child = await new Command(process.execPath, { args: [
      "tools/publish-plugin-release.ts",
      "zion",
      catalog,
      join(source, "publisher.pub"),
      source,
    ] }).output();
    assertNotEquals(child.code, 0);
    assertMatch(new TextDecoder().decode(child.stderr), /install the current Zion Plugin/);
    assertEquals(await readdir(root), []);
  }));

async function writePublishableAgentFixture(
  source: string,
  pluginId: string,
  version: string,
  artifactDigestHex: string,
) {
  await mkdir(source, { recursive: true });
  const packagePath = join(source, `${pluginId}${PLUGIN_PACKAGE_EXTENSION}`);
  await writeFile(packagePath, JSON.stringify({ id: pluginId, version }));
  const packageDigest = await sha256(packagePath);
  await writeFile(
    join(source, `${pluginId}.release.json`),
    JSON.stringify({
      release_schema: 4,
      plugin_id: pluginId,
      plugin_version: version,
      plugin_kind: "agent_provider",
      package_digest: `sha256:${packageDigest}`,
      artifact_digest: `sha256:${artifactDigestHex}`,
      artifact_url:
        `https://matrix.stormbird.xyz/plugin-artifacts/${packageDigest}/${pluginId}${PLUGIN_PACKAGE_EXTENSION}`,
      publisher: "matrix-first-party",
      signature: "signed-fixture",
      supported_platforms: [],
      runtime_artifacts: [],
    }),
  );
  const pubKey = join(source, "publisher.pub");
  await writeFile(pubKey, "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIFixtureKey test@example\n");
  return pubKey;
}

test("plugin-publish refuses writes into the legacy read-only plugin-catalog directory", () =>
  fixture(async (root) => {
    const source = join(root, "source");
    const pubKey = await writePublishableAgentFixture(source, "example", "1.0.0", "a".repeat(64));
    const legacyCatalog = join(root, "plugin-catalog");
    const child = await new Command(process.execPath, { args: [
      "tools/publish-plugin-release.ts",
      "example",
      legacyCatalog,
      pubKey,
      source,
    ] }).output();
    assertNotEquals(child.code, 0);
    assertMatch(
      new TextDecoder().decode(child.stderr),
      /Refusing to publish into legacy read-only Catalog root/,
    );
    assertEquals((await readdir(root)).includes("plugin-catalog"), false);
  }));

test("plugin-publish rejects cross-root version collisions against legacy plugin-catalog", () =>
  fixture(async (root) => {
    const source = join(root, "source");
    const canonicalDigest = "b".repeat(64);
    const legacyDigest = "c".repeat(64);
    const pubKey = await writePublishableAgentFixture(source, "example", "1.0.0", canonicalDigest);
    const legacyCatalog = join(root, "plugin-catalog");
    const canonicalCatalog = join(root, "plugins", "catalog");
    await mkdir(legacyCatalog, { recursive: true });
    await writeFile(
      join(legacyCatalog, `example-1.0.0-${legacyDigest}.release.json`),
      "{}",
    );

    const conflicting = await new Command(process.execPath, { args: [
      "tools/publish-plugin-release.ts",
      "example",
      canonicalCatalog,
      pubKey,
      source,
    ] }).output();
    assertNotEquals(conflicting.code, 0);
    assertMatch(
      new TextDecoder().decode(conflicting.stderr),
      new RegExp(`already published as a different release.*sha256:${legacyDigest}`),
    );
    assertEquals((await readdir(root)).includes("plugins"), false);

    // An identical digest in legacy plugin-catalog is not a conflict.
    await rm(join(legacyCatalog, `example-1.0.0-${legacyDigest}.release.json`));
    await writeFile(
      join(legacyCatalog, `example-1.0.0-${canonicalDigest}.release.json`),
      "{}",
    );
    const matching = await new Command(process.execPath, { args: [
      "tools/publish-plugin-release.ts",
      "example",
      canonicalCatalog,
      pubKey,
      source,
    ] }).output();
    // The matching version passes collision detection. The unreviewed
    // fixture must still stop before publication (positive case in the shell test).
    assertNotEquals(matching.code, 0);
    assertMatch(new TextDecoder().decode(matching.stderr), /Unreviewed release\/old-matrix/);
    assertEquals((await readdir(root)).includes("plugins"), false);
  }));
