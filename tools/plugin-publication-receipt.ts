export interface PluginPublicationReceiptIdentity {
  schema_version: number;
  plugin_id: string;
  plugin_version: string;
  package_digest: string;
  artifact_digest: string;
  publisher: string;
  catalog_package: string;
  catalog_release: string;
  published_urls: string[];
}

export interface PluginPublicationReceipt
  extends PluginPublicationReceiptIdentity {
  published_at: string;
}

export function resolveImmutableReceipt(
  identity: PluginPublicationReceiptIdentity,
  existingText?: string,
  now = new Date(),
): { receipt: PluginPublicationReceipt; text: string } {
  let publishedAt = now.toISOString();
  if (existingText !== undefined) {
    let existing: unknown;
    try {
      existing = JSON.parse(existingText);
    } catch {
      throw new Error("immutable publication receipt is not valid JSON");
    }
    if (
      typeof existing !== "object" || existing === null ||
      !("published_at" in existing) ||
      typeof existing.published_at !== "string"
    ) {
      throw new Error("immutable publication receipt has no published_at");
    }
    const parsed = new Date(existing.published_at);
    if (
      Number.isNaN(parsed.valueOf()) ||
      parsed.toISOString() !== existing.published_at
    ) {
      throw new Error("immutable publication receipt has invalid published_at");
    }
    publishedAt = existing.published_at;
  }

  const receipt = { ...identity, published_at: publishedAt };
  const text = `${JSON.stringify(receipt, null, 2)}\n`;
  if (existingText !== undefined && existingText !== text) {
    throw new Error(
      "immutable publication receipt does not match the release identity",
    );
  }
  return { receipt, text };
}

export const RETIRED_ARTIFACT_HOST = "cowboy.stormbird.xyz";

/**
 * Releases bind their artifact URLs forever, and Machines fetch from them, so
 * a new release must not sign the retired origin back into use.
 */
export function rejectRetiredArtifactOrigin(release: {
  artifact_url: string;
  runtime_artifacts: ReadonlyArray<{
    components: ReadonlyArray<{ artifact_url: string }>;
  }>;
}): void {
  const urls = [
    release.artifact_url,
    ...release.runtime_artifacts.flatMap((target) =>
      target.components.map((component) => component.artifact_url)
    ),
  ];
  const retired = urls.find((url) =>
    new URL(url).hostname === RETIRED_ARTIFACT_HOST
  );
  if (retired !== undefined) {
    throw new Error(
      `artifact URL uses the retired origin: ${retired}; rebuild with https://matrix.stormbird.xyz/plugin-artifacts`,
    );
  }
}
