import { readFile } from "node:fs/promises";
import {
  PROVIDER_PACKAGE_SCHEMA_VERSION,
  compareProviderVersions,
  validateProviderManifest,
  validateTelemetryBackendContract,
} from "./src/index.ts";
import {
  documentTranslatorBinding,
  evalMetricPackBinding,
  reviewPackageBinding,
} from "./src/pluginKinds.ts";

function record(value: unknown): Record<string, unknown> | null {
  return typeof value === "object" && value !== null && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

if (process.argv.slice(2).length === 0) {
  throw new Error("usage: validate-packages.ts <package.cowboy-plugin>...");
}

for (const path of process.argv.slice(2)) {
  const plugin = record(JSON.parse(await readFile(path, "utf8")));
  if (!plugin || plugin.package_schema !== 1) {
    throw new Error(`${path}: unsupported Plugin package envelope`);
  }
  const payload = record(plugin.payload);
  if (
    payload?.kind === "eval_metric_pack" ||
    record(plugin.manifest)?.kind === "eval_metric_pack"
  ) {
    const binding = evalMetricPackBinding(plugin);
    console.log(
      `${binding.plugin_id}\t${binding.plugin_version}\tTypeScript eval metric pack binding verified`,
    );
    continue;
  }
  if (
    payload?.kind === "document_translator" ||
    record(plugin.manifest)?.kind === "document_translator"
  ) {
    const binding = documentTranslatorBinding(plugin);
    console.log(
      `${binding.plugin_id}\t${binding.plugin_version}\tTypeScript document translator binding verified`,
    );
    continue;
  }
  if (payload?.kind === "telemetry_backend") {
    const contract = validateTelemetryBackendContract(payload.contract);
    const manifest = record(plugin.manifest);
    if (
      manifest?.kind !== "telemetry_backend" ||
      manifest.id !== contract.id ||
      manifest.version !== contract.version ||
      Object.keys(payload).some((key) => !["kind", "contract"].includes(key))
    ) {
      throw new Error(`${path}: telemetry payload binding mismatch`);
    }
    console.log(`${contract.id}\t${contract.version}\tTypeScript telemetry contract verified`);
    continue;
  }
  if (payload?.kind === "workspace_extension" || payload?.kind === "review_extension") {
    const binding = reviewPackageBinding(plugin, compareProviderVersions);
    console.log(
      `${binding.plugin_id}	${binding.plugin_version}	TypeScript data-only review package binding verified`,
    );
    continue;
  }
  if (payload?.kind !== "agent_provider") continue;
  const envelope = record(payload.contract);
  if (
    !envelope ||
    envelope.package_schema !==
      (record(envelope.manifest)?.backends === undefined ? 2 : PROVIDER_PACKAGE_SCHEMA_VERSION)
  ) {
    throw new Error(`${path}: unsupported Agent Provider payload`);
  }
  if (
    typeof envelope.contract_fingerprint !== "string" ||
    !/^sha256:[0-9a-f]{64}$/i.test(envelope.contract_fingerprint)
  ) {
    throw new Error(`${path}: invalid Provider contract fingerprint`);
  }
  validateProviderManifest(envelope.manifest);
  const manifest = envelope.manifest as { id: string; version: string };
  console.log(`${manifest.id}\t${manifest.version}\tTypeScript contract verified`);
}
