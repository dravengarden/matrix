import { test } from "bun:test";
import {
  RETIRED_ARTIFACT_HOST,
  rejectRetiredArtifactOrigin,
  resolveImmutableReceipt,
} from "./plugin-publication-receipt.ts";

const identity = {
  schema_version: 1,
  plugin_id: "codex",
  plugin_version: "1.0.0",
  package_digest: `sha256:${"1".repeat(64)}`,
  artifact_digest: `sha256:${"2".repeat(64)}`,
  publisher: "cowboy-first-party",
  catalog_package: "/catalog/codex.cowboy-plugin",
  catalog_release: "/catalog/codex.release.json",
  published_urls: ["https://cowboy.example/plugin-artifacts/digest/codex"],
};

test("publication receipt retries preserve the original timestamp", () => {
  const first = resolveImmutableReceipt(
    identity,
    undefined,
    new Date("2026-08-15T04:00:00.000Z"),
  );
  const retried = resolveImmutableReceipt(
    identity,
    first.text,
    new Date("2026-08-16T04:00:00.000Z"),
  );
  if (retried.text !== first.text) {
    throw new Error("an identical retry changed the immutable receipt");
  }
  if (retried.receipt.published_at !== "2026-08-15T04:00:00.000Z") {
    throw new Error("an identical retry changed published_at");
  }
});

test("publication receipt retries reject changed release identity", () => {
  const first = resolveImmutableReceipt(identity, undefined);
  let rejected = false;
  try {
    resolveImmutableReceipt(
      { ...identity, artifact_digest: `sha256:${"3".repeat(64)}` },
      first.text,
    );
  } catch {
    rejected = true;
  }
  if (!rejected) throw new Error("changed release identity was accepted");
});

test("publication receipt retries reject invalid timestamps", () => {
  const first = resolveImmutableReceipt(identity, undefined);
  const invalid = first.text.replace(first.receipt.published_at, "not-a-date");
  let rejected = false;
  try {
    resolveImmutableReceipt(identity, invalid);
  } catch {
    rejected = true;
  }
  if (!rejected) throw new Error("invalid receipt timestamp was accepted");
});

test("publication rejects package and runtime URLs on the retired origin", () => {
  const url = (host: string) => `https://${host}/plugin-artifacts/digest/name`;
  const current = url("matrix.stormbird.xyz");
  const retired = url(RETIRED_ARTIFACT_HOST);
  const release = (packageUrl: string, runtimeUrl: string) => ({
    artifact_url: packageUrl,
    runtime_artifacts: [{ components: [{ artifact_url: runtimeUrl }] }],
  });
  rejectRetiredArtifactOrigin(release(current, current));
  for (const stale of [release(retired, current), release(current, retired)]) {
    let message = "";
    try {
      rejectRetiredArtifactOrigin(stale);
    } catch (error) {
      message = String(error);
    }
    if (!message.includes(retired)) {
      throw new Error("a retired artifact origin was accepted");
    }
  }
});
