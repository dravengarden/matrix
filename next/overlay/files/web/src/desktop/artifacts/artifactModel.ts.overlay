import type { ArtifactFileResponse, ArtifactTreeEntry } from "../../api/artifactBrowserApi";
import type { ReviewNote } from "../docReview/annotations";
import { compileReviewText } from "../docReview/annotations";

export type ViewerKind =
  | "markdown"
  | "metadata"
  | "specMetadata"
  | "image"
  | "json"
  | "log"
  | "diff"
  | "code"
  | "binary";
export function viewerKind(file: ArtifactFileResponse): ViewerKind {
  if (
    file.encoding === "base64" &&
    /^image\/(png|jpeg|gif|webp|avif)$/.test(file.mime_hint) &&
    !file.truncated
  )
    return "image";
  if (file.encoding !== "utf8") return "binary";
  if (/\.md$/i.test(file.name)) return "markdown";
  if (file.name === "item.ts") return "metadata";
  if (file.name === "spec.ts" && file.path.startsWith("specs/changes/")) return "specMetadata";
  if (/\.jsonl?$/i.test(file.name)) return "json";
  if (/\.(log|txt)$/i.test(file.name)) return "log";
  if (/\.(diff|patch)$/i.test(file.name)) return "diff";
  return "code";
}
export function artifactRevision(file: ArtifactFileResponse): string {
  // Protocol 70 does not expose a reliable mtime. Hash the preview itself.
  const content =
    file.encoding === "utf8" ? file.text : file.encoding === "base64" ? file.base64 : "";
  return JSON.stringify([file.mtime_ms, file.size, textRevision(content)]);
}
export function textRevision(text: string): string {
  let hash = 2166136261;
  for (let i = 0; i < text.length; i++) hash = Math.imul(hash ^ text.charCodeAt(i), 16777619);
  return (hash >>> 0).toString(16);
}
export function orderEntries(entries: readonly ArtifactTreeEntry[]) {
  const rank = (e: ArtifactTreeEntry) =>
    /\.md$/i.test(e.name) ? 0 : e.name === "item.ts" || e.name === "spec.ts" ? 1 : 2;
  return [...entries].sort((a, b) => rank(a) - rank(b) || a.name.localeCompare(b.name));
}
export type ArtifactNotes = Record<string, { revision: string; notes: ReviewNote[] }>;
export function compileArtifactNotes(notes: ArtifactNotes) {
  return Object.entries(notes)
    .map(([path, value]) => compileReviewText(path, value.revision, value.notes))
    .filter(Boolean)
    .join("\n\n");
}
export function metadataFields(text: string): [string, string][] {
  return ["title", "recipe", "projects", "created", "id"].flatMap((key) => {
    const match = new RegExp("\\b" + key + "\\s*:\\s*(\\[[^\\]]*\\]|[\"'][^\"']*[\"'])").exec(text);
    return match?.[1] ? [[key, match[1].replace(/[[\]"']/g, "")]] : [];
  });
}
