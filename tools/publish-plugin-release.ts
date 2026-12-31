import { createHash } from "node:crypto";
import { Command } from "./lib/command.ts";
import oldReleases from "./old-matrix-releases.json";
import { readdir, readFile } from "node:fs/promises";
import { basename, dirname, join, resolve } from "node:path";
import memoryBackendSchema from "../components/plugin-contract/memory-backend.schema.json";
import {
  evalMetricPackBinding,
  reviewPackageBinding,
} from "../components/provider-ui/src/pluginKinds.ts";
import { compareVersion } from "./plugin-component-closure.ts";
import { rejectRetiredArtifactOrigin, resolveImmutableReceipt } from "./plugin-publication-receipt.ts";
import { vendorHosted } from "./vendor-runtime-artifacts.ts";
import { copyImmutable, copyImmutableText, exists, sha256 } from "./immutable-publication.ts";

export const PLUGIN_PACKAGE_EXTENSION = ".cowboy-plugin";

interface PluginRelease {
  release_schema: number;
  plugin_id: string;
  plugin_version: string;
  plugin_kind: string;
  package_digest: string;
  artifact_digest: string;
  artifact_url: string;
  publisher: string;
  host_bundle_digest?: string;
  signature: string;
  supported_platforms: unknown[];
  runtime_artifacts: Array<{
    os: string;
    architecture: string;
    components: Array<{
      command: string;
      dependency: string;
      version: string;
      artifact_url: string;
      artifact_digest: string;
      artifact_format: "raw" | "tar_gz";
    }>;
  }>;
}

if (import.meta.main) {
  await publishFromCli();
}

async function validateReleasePayload(
  pluginId: string,
  sourceRoot: string,
  packagePath: string,
  release: PluginRelease,
): Promise<string> {
  if (
    release.plugin_id !== pluginId ||
    ![1, 2, 3, 4, 5, 6, 7, 8, 9].includes(release.release_schema) ||
    (release.release_schema === 9) !== (release.plugin_kind === "eval_metric_pack") ||
    (release.release_schema === 3 && release.plugin_kind !== "workspace_extension") ||
    (release.release_schema === 4 && release.plugin_kind !== "agent_provider") ||
    (release.release_schema === 5 &&
      !["memory_backend", "call_profile"].includes(release.plugin_kind)) ||
    (release.release_schema === 6 && release.plugin_kind !== "mcp_server") ||
    (release.release_schema === 7 && release.plugin_kind !== "machine_browser") ||
    (release.release_schema === 8 &&
      !["workspace_extension", "review_extension"].includes(release.plugin_kind))
  ) {
    throw new Error("release identity or schema mismatch");
  }
  if (!release.signature.trim()) throw new Error("Plugin release is unsigned");
  rejectRetiredArtifactOrigin(release);
  const packageDigest = await sha256(packagePath);
  if (release.package_digest !== `sha256:${packageDigest}`) {
    throw new Error("Plugin package digest mismatch");
  }
  // Schema 8 is an exact rollback boundary, not an optional newer spelling
  // for old workspace contracts. Check the package binding before copying any
  // artifact or publishing its release marker.
  if (release.plugin_kind === "workspace_extension" || release.plugin_kind === "review_extension") {
    const binding = reviewPackageBinding(
      JSON.parse(await readFile(packagePath, "utf8")),
      compareVersion,
    );
    if (
      binding.plugin_id !== release.plugin_id ||
      binding.plugin_version !== release.plugin_version ||
      binding.plugin_kind !== release.plugin_kind ||
      binding.release_schema !== release.release_schema ||
      release.host_bundle_digest !== undefined ||
      !Array.isArray(release.runtime_artifacts) ||
      release.runtime_artifacts.some(
        (target) => !Array.isArray(target.components) || target.components.length !== 0,
      )
    ) {
      throw new Error("Invalid data-only review Plugin release binding");
    }
  }
  if (release.plugin_kind === "eval_metric_pack") {
    const binding = evalMetricPackBinding(JSON.parse(await readFile(packagePath, "utf8")));
    if (
      binding.plugin_id !== release.plugin_id ||
      binding.plugin_version !== release.plugin_version ||
      release.host_bundle_digest !== undefined ||
      !Array.isArray(release.supported_platforms) ||
      release.supported_platforms.length !== 0 ||
      !Array.isArray(release.runtime_artifacts) ||
      release.runtime_artifacts.length !== 0
    ) {
      throw new Error("Invalid declarative eval metric pack release binding");
    }
  }
  // Verification deliberately accepts previously signed packages. Publication
  // must not reintroduce a retired backend, even with a pre-existing signature.
  if (release.plugin_kind === "memory_backend") {
    const { payload } = JSON.parse(await readFile(packagePath, "utf8"));
    if (
      pluginId !== "zion" ||
      payload?.kind !== "memory_backend" ||
      payload.contract?.id !== "zion" ||
      payload.contract?.protocol !== "zion_http_v1"
    ) {
      throw new Error("Memory backend is retired or unsupported; use Zion instead");
    }
    // Match MemoryBackendContract.validate_for_use: historical verification
    // accepts old tool names, but new publication admits only Zion's catalog.
    const tools: unknown = payload.contract.tools;
    const allowed = memoryBackendSchema.properties.tools.items.enum;
    if (
      !Array.isArray(tools) ||
      tools.some((tool) => typeof tool !== "string" || !allowed.includes(tool)) ||
      new Set(tools).size !== tools.length
    ) {
      throw new Error("Unsupported memory backend tools; install the current Zion Plugin");
    }
  }
  if (
    release.release_schema !== 4 &&
    (release.release_schema === 2) !== (release.host_bundle_digest !== undefined)
  ) {
    throw new Error("Plugin release/host bundle schema mismatch");
  }
  const hostBundleSource = `${sourceRoot}/${pluginId}.hostbundle.json`;
  if (release.host_bundle_digest !== undefined) {
    digestValue(release.host_bundle_digest);
    if (!(await exists(hostBundleSource))) {
      throw new Error("bound Plugin host bundle is missing");
    }
    if (release.host_bundle_digest !== `sha256:${await sha256(hostBundleSource)}`) {
      throw new Error("Plugin host bundle digest mismatch");
    }
  } else if (await exists(hostBundleSource)) {
    throw new Error("Plugin host bundle is not bound by the signed release");
  }
  return hostBundleSource;
}

// Freeze the complete release identities packed at 444e09200a. Only the
// transport URL and signature are added later. A new runtime binding needs
// separate review even if the package and host bundle are unchanged.
async function requireOldRelease(release: PluginRelease) {
  const identity = { ...release, signature: undefined, artifact_url: undefined };
  const digest = createHash("sha256").update(JSON.stringify(identity)).digest("hex");
  if (!Object.hasOwn(oldReleases, release.plugin_id) ||
      oldReleases[release.plugin_id as keyof typeof oldReleases] !== digest) {
    throw new Error("Unreviewed release/old-matrix plugin or runtime digest");
  }
  const check = await new Command("bash", {
    args: [join(import.meta.dir, "old-matrix-source.sh")],
  }).output();
  if (!check.success) throw new Error("Publication requires the protected release/old-matrix tip");
}

async function publishFromCli() {
  const pluginId = process.argv.slice(2)[0] ?? "";
  const rawCatalogRoot = process.argv.slice(2)[1] ?? "";
  const publicKeyPath = process.argv.slice(2)[2] ?? "";
  // Third-party publishers build outside this repository and pass their output.
  const outputRoot = process.argv.slice(2)[3];
  if (!/^[a-z0-9]+(?:-[a-z0-9]+)*$/.test(pluginId)) {
    throw new Error("Plugin id must use lowercase kebab-case");
  }
  if (!rawCatalogRoot.startsWith("/")) {
    throw new Error("Catalog root must be absolute");
  }
  const catalogRoot = resolve(rawCatalogRoot);
  if (basename(catalogRoot) === "plugin-catalog") {
    const canonical = join(dirname(catalogRoot), "plugins", "catalog");
    throw new Error(
      `Refusing to publish into legacy read-only Catalog root ${catalogRoot}; publish into ${canonical} instead`,
    );
  }
  if (outputRoot !== undefined && !outputRoot.startsWith("/")) {
    throw new Error("Plugin output directory must be absolute");
  }

  const sourceRoot = outputRoot ?? `dist/plugins/${pluginId}`;
  const packagePath = `${sourceRoot}/${pluginId}${PLUGIN_PACKAGE_EXTENSION}`;
  const releasePath = `${sourceRoot}/${pluginId}.release.json`;
  const release = JSON.parse(await readFile(releasePath, "utf8")) as PluginRelease;
  const hostBundleSource = await validateReleasePayload(pluginId, sourceRoot, packagePath, release);

const publicKey = (await readFile(publicKeyPath, "utf8")).trim();
if (!publicKey.startsWith("ssh-ed25519 ") || publicKey.includes("PRIVATE KEY")) {
  throw new Error("Plugin publisher public key is not Ed25519");
}
// A version names one release forever across every Catalog root the Controller
// reads. Two releases of one Plugin version (whether from concurrent tasks or
// across the canonical `plugins/catalog` and legacy `plugin-catalog` roots)
// would make the latest version ambiguous and fail closed all default hosts.
const otherRelease = new RegExp(
  `^${escapeRegExp(pluginId)}-${escapeRegExp(
    release.plugin_version,
  )}-([0-9a-f]{64})\\.release\\.json$`,
);
const siblingLegacyRoot =
  basename(catalogRoot) === "catalog" && basename(dirname(catalogRoot)) === "plugins"
    ? join(dirname(dirname(catalogRoot)), "plugin-catalog")
    : undefined;
const conflictRoots = siblingLegacyRoot ? [catalogRoot, siblingLegacyRoot] : [catalogRoot];
const sameVersion: string[] = [];
for (const root of conflictRoots) {
  for (const name of await readdir(root).catch(() => [] as string[])) {
    const digest = otherRelease.exec(name)?.[1];
    if (digest !== undefined && digest !== digestValue(release.artifact_digest)) {
      sameVersion.push(root === catalogRoot ? `sha256:${digest}` : `sha256:${digest} in ${root}`);
    }
  }
}
if (sameVersion.length > 0) {
  throw new Error(
    `${pluginId} ${release.plugin_version} is already published as a different release (${sameVersion.join(
      ", ",
    )}); bump the version instead of publishing beside it`,
  );
}
await requireOldRelease(release);
await copyImmutableText(
  publicKey,
  `${catalogRoot}/trusted-publishers/${release.publisher}.pub`,
  0o644,
);

const published: string[] = [];
const packageTarget = publicationTarget(release.artifact_url, release.package_digest);
await copyImmutable(
  packagePath,
  `${catalogRoot}/artifacts/${packageTarget.digest}/${packageTarget.name}`,
  0o644,
);
published.push(release.artifact_url);

for (const target of release.runtime_artifacts) {
  for (const component of target.components) {
    if (vendorHosted(target, component)) continue;
    const extension = component.artifact_format === "tar_gz" ? ".tar.gz" : "";
    const localPath = `${sourceRoot}/runtime/${target.os}-${target.architecture}/${component.command}${extension}`;
    const digest = await sha256(localPath);
    if (component.artifact_digest !== `sha256:${digest}`) {
      throw new Error(`runtime artifact digest mismatch for ${component.command}`);
    }
    const remote = publicationTarget(component.artifact_url, component.artifact_digest);
    await copyImmutable(
      localPath,
      `${catalogRoot}/artifacts/${remote.digest}/${remote.name}`,
      0o644,
    );
    published.push(component.artifact_url);
  }
}

const releaseDigest = digestValue(release.artifact_digest);
const catalogStem = `${pluginId}-${release.plugin_version}-${releaseDigest}`;
const catalogPackage = `${catalogRoot}/${catalogStem}${PLUGIN_PACKAGE_EXTENSION}`;
const catalogRelease = `${catalogRoot}/${catalogStem}.release.json`;
const catalogHostBundle = `${catalogRoot}/${catalogStem}.hostbundle.json`;
await copyImmutable(packagePath, catalogPackage, 0o644);
if (release.host_bundle_digest !== undefined) {
  await copyImmutable(hostBundleSource, catalogHostBundle, 0o644);
}
// The release envelope is the Catalog commit marker. Publish every byte it
// binds first so a concurrent refresh sees either the old Catalog or one
// complete immutable release, never a package/host half-transaction.
await copyImmutable(releasePath, catalogRelease, 0o644);

const receiptIdentity = {
  schema_version: 1,
  plugin_id: pluginId,
  plugin_version: release.plugin_version,
  package_digest: release.package_digest,
  artifact_digest: release.artifact_digest,
  publisher: release.publisher,
  catalog_package: catalogPackage,
  catalog_release: catalogRelease,
  published_urls: [...new Set(published)].sort(),
};
const receiptPath = `${catalogRoot}/receipts/${catalogStem}.json`;
const existingReceipt = (await exists(receiptPath))
  ? await readFile(receiptPath, "utf8")
  : undefined;
const { receipt, text: receiptText } = resolveImmutableReceipt(receiptIdentity, existingReceipt);
await copyImmutableText(receiptText, receiptPath, 0o644);
console.log(JSON.stringify({ ...receipt, receipt: receiptPath }));
}

function publicationTarget(
  artifactUrl: string,
  artifactDigest: string,
): { digest: string; name: string } {
  const url = new URL(artifactUrl);
  if (url.protocol !== "https:" || url.href.includes("latest")) {
    throw new Error(`artifact URL is not immutable HTTPS: ${artifactUrl}`);
  }
  const parts = url.pathname.split("/").filter(Boolean);
  if (parts.length < 3 || parts.at(-3) !== "plugin-artifacts") {
    throw new Error(`artifact URL is outside the Plugin publication route: ${artifactUrl}`);
  }
  const digest = digestValue(artifactDigest);
  const urlDigest = parts.at(-2) ?? "";
  const name = parts.at(-1) ?? "";
  if (urlDigest !== digest || !/^[A-Za-z0-9._-]+$/.test(name)) {
    throw new Error(`artifact URL does not bind its digest: ${artifactUrl}`);
  }
  return { digest, name };
}

function escapeRegExp(value: string): string {
  return value.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

function digestValue(value: string): string {
  const match = /^sha256:([a-f0-9]{64})$/.exec(value);
  if (!match) throw new Error(`invalid SHA-256 digest ${value}`);
  return match[1];
}
