import {
  array,
  record,
  decodeUploadReceipt,
  decodeUploadPart,
  fromService,
  Refusal,
  type T_UploadPart,
} from "../crates/service/contract.generated.ts";
import type { Call } from "./service.ts";
import type { Json } from "./wire.ts";

const limit = 8 * 1024 * 1024;
const path = (digest: string) => "/v1/uploads/" + digest;
const init = (): RequestInit => ({
  signal: AbortSignal.timeout(30000),
  credentials: "same-origin",
  cache: "no-store",
  redirect: "error",
});
async function hash(bytes: Uint8Array<ArrayBuffer>): Promise<string> {
  const raw = await crypto.subtle.digest("SHA-256", bytes);
  return Array.from(new Uint8Array(raw), (b) => b.toString(16).padStart(2, "0")).join("");
}
interface Upload {
  part: T_UploadPart;
  bytes: Uint8Array<ArrayBuffer>;
  media: string;
}
export async function prepare(content: unknown, textBody: unknown): Promise<Upload[]> {
  if (typeof textBody !== "string" || new TextEncoder().encode(textBody).length > 262144)
    throw new Error("Invalid text");
  const tokens = /!\[[^\]]*\]\((?:matrix-att:|cowboy-att:)[^)]+\)/g;
  const sections = textBody.split(tokens);
  const inline = sections.length - 1;
  const fragments: string[] = [];
  if (!array(content) || content.length > 17) throw new Error("Invalid attachments");
  const result: Upload[] = [];
  let total = 0;
  for (const item of content) {
    if (!record(item)) throw new Error("Invalid block");
    if (item["type"] === "text" && typeof item["text"] === "string") {
      fragments.push(item["text"]);
      continue;
    }
    const image = item["type"] === "image";
    const block = image ? item : item["resource"];
    if (!record(block) || (!image && item["type"] !== "resource"))
      throw new Error("Unsupported block");
    const media = block["mimeType"],
      uri = block["uri"],
      text = block["text"],
      data = image ? block["data"] : block["blob"];
    if (
      typeof media !== "string" ||
      (!image && (typeof uri !== "string" || !uri.startsWith("attachment:///")))
    )
      throw new Error("Invalid media");
    let bytes: Uint8Array<ArrayBuffer>;
    if (!image && typeof text === "string" && data === undefined)
      bytes = new TextEncoder().encode(text);
    else if (typeof data === "string" && data.length <= 12 * 1024 * 1024)
      bytes = Uint8Array.from(atob(data), (c) => c.charCodeAt(0));
    else throw new Error("Invalid data");
    total += bytes.length;
    if (total > limit || bytes.length === 0) throw new Error("Invalid attachment size");
    const name =
      !image && typeof uri === "string"
        ? decodeURIComponent(uri.slice("attachment:///".length))
        : "image";
    const part = decodeUploadPart({
      type: image ? "image" : "file",
      name,
      digest: await hash(bytes),
    });
    if (part instanceof Refusal) throw new Error("Invalid attachment");
    result.push({ part, bytes, media });
  }
  // The current composer emits text segments as well as the original
  // text. Only the original crosses the API. Verify every inline slot.
  if (
    result.length > 8 ||
    inline > result.length ||
    result.slice(0, inline).some((v) => v.part.type !== "image") ||
    (fragments.length > 0 &&
      JSON.stringify(fragments) !== JSON.stringify(sections.filter((v) => v.trim().length > 0)))
  )
    throw new Error("Incomplete prompt");
  return result;
}

export async function put(call: Call, { part, bytes, media }: Upload): Promise<boolean> {
  // The only repeat is the immutable PUT. Never advance on a missing receipt.
  for (let n = 0; n < 2; n++) {
    try {
      const reply = await call(path(part.digest), {
        ...init(),
        method: "PUT",
        headers: { "content-type": media },
        body: bytes,
      });
      if (!reply.ok) {
        if (reply.status >= 500) continue;
        return false;
      }
      const raw: unknown = await reply.json();
      const receipt = fromService(() => decodeUploadReceipt(raw));
      return (
        !(receipt instanceof Refusal) &&
        receipt.digest === part.digest &&
        receipt.bytes === bytes.length &&
        receipt.media === media
      );
    } catch {
      continue;
    }
  }
  return false;
}
// Page memory only. Never cache an unconfirmed PUT or an unchecked GET.
export function remember(cache: Map<string, Blob>, item: Upload): void {
  const { bytes, media, part } = item;
  if (bytes.length === 0 || bytes.length > limit) return;
  cache.delete(part.digest);
  let size = bytes.length;
  for (const blob of cache.values()) size += blob.size;
  for (const [key, blob] of cache) {
    if (size <= limit && cache.size < 32) break;
    size -= blob.size;
    cache.delete(key);
  }
  cache.set(part.digest, new Blob([bytes], { type: media }));
}

export async function restore(call: Call, part: T_UploadPart, cache?: Map<string, Blob>): Promise<Json> {
  const local = cache?.get(part.digest);
  const reply = local ? new Response(local) : await call(path(part.digest), init());
  if (!reply.ok) throw new Error("Attachment unavailable");
  const bytes = new Uint8Array(await reply.arrayBuffer());
  const mimeType = reply.headers.get("content-type");
  if (mimeType === null || bytes.length > limit || (await hash(bytes)) !== part.digest)
    throw new Error("Invalid attachment");
  if (cache && !local) remember(cache, { part, bytes, media: mimeType });
  let str = "";
  for (let i = 0; i < bytes.length; i += 16384)
    str += String.fromCharCode(...bytes.subarray(i, i + 16384));
  const data = btoa(str);
  return part.type === "image"
    ? { type: "image", data, mimeType }
    : {
        type: "resource",
        resource: { uri: "attachment:///" + encodeURIComponent(part.name), mimeType, blob: data },
      };
}
