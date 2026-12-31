import {
  array,
  record,
  decodeUploadReceipt,
  decodeUploadPart,
  fromService,
  Refusal,
  type T_UploadPart,
} from "../crates/service/contract.generated.ts";
import { download, transferMs } from "./link.ts";
import type { Call } from "./service.ts";
import type { Json } from "./wire.ts";

const cacheLimit = 8 * 1024 * 1024;
// client_ws.rs leaves Axum's 16 MiB frame size unchanged. Content
// includes base64 and JSON escapes. The local cache is independent.
const limit = 16 * 1024 * 1024;
const path = (digest: string) => "/v1/uploads/" + digest;
const init = (signal = AbortSignal.timeout(30000)): RequestInit => ({
  signal,
  credentials: "same-origin",
  cache: "no-store",
  redirect: "error",
});
async function hash(bytes: Uint8Array<ArrayBuffer>): Promise<string> {
  const raw = await crypto.subtle.digest("SHA-256", bytes);
  return Array.from(new Uint8Array(raw), (b) => b.toString(16).padStart(2, "0")).join("");
}
interface Upload {
  displayName?: string;
  part: T_UploadPart;
  bytes: Uint8Array<ArrayBuffer>;
  media: string;
}
export class PromptProblem extends Error {}
export async function prepare(content: unknown, textBody: unknown): Promise<Upload[]> {
  if (typeof textBody !== "string" || new TextEncoder().encode(textBody).length > 262144)
    throw new PromptProblem("Text exceeds the 256 KiB limit.");
  const tokens = /!\[[^\]]*\]\((?:matrix-att:|cowboy-att:)[^)]+\)/g;
  const sections = textBody.split(tokens);
  // Both editors insert named tokens for files as well as images. The
  // worker consumes one block per token, then appends unplaced blocks.
  const inline = Array.from(textBody.matchAll(tokens), ([token]) => token.slice(2, token.indexOf("]")));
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
    else if (typeof data === "string" && data.length <= limit)
      bytes = Uint8Array.from(atob(data), (c) => c.charCodeAt(0));
    else throw new Error("Invalid data");
    total += bytes.length;
    if (bytes.length === 0) throw new PromptProblem("An attachment is empty.");
    if (total > limit)
      throw new PromptProblem("Attachments exceed 16 MiB when encoded.");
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
    const label = inline[result.length]?.trim();
    const displayName = image
      ? (label === undefined || label === "" ? `Image ${result.length + 1}` : label)
      : name;
    result.push({ part, bytes, media, displayName });
  }
  // The current composer emits text segments as well as the original
  // text. Only the original crosses the API. Verify every inline slot.
  if (total > 8 * 1024 * 1024 && new TextEncoder().encode(JSON.stringify(content)).length > limit)
    throw new PromptProblem("Attachments exceed 16 MiB when encoded.");
  if (result.length > 8) throw new PromptProblem("Choose at most eight attachments.");
  if (inline.length > result.length)
    throw new PromptProblem("Incomplete prompt. An attachment is missing. Remove its chip or attach the file again.");
  if (
    inline.some((label, index) => {
      const part = result[index]?.part;
      return part === undefined || (part.type === "file" && part.name.replaceAll("]", "") !== label);
    }) ||
    (fragments.length > 0 &&
      JSON.stringify(fragments) !== JSON.stringify(sections.filter((v) => v.trim().length > 0)))
  )
    throw new PromptProblem("Incomplete prompt. The text and attachments do not match.");
  return result;
}

export async function put(
  call: Call, { part, bytes, media }: Upload, session?: string, cache?: Attachments,
  refused?: (status: number) => void, cancel?: AbortSignal,
): Promise<boolean> {
  // The only repeat is the immutable PUT. Never advance on a missing receipt.
  for (let n = 0; n < (session === undefined ? 2 : 3); n++) {
    if (session !== undefined && n > 0)
      await new Promise((resolve) => setTimeout(resolve, n === 1 ? 500 : 2500));
    if (cancel?.aborted === true) return false;
    cache?.check();
    try {
      const timeout = AbortSignal.timeout(session === undefined ? 30000 : transferMs(bytes.length));
      const reply = await call(path(part.digest), {
        ...init(cancel === undefined ? timeout : AbortSignal.any([timeout, cancel])),
        method: "PUT",
        headers: { "content-type": media, ...(session === undefined ? {} : { "matrix-session": session }) },
        body: bytes,
      });
      if (!reply.ok) {
        if (reply.status === 408 || reply.status >= 500) continue;
        if (reply.status >= 400) refused?.(reply.status);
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
      if (cancel?.aborted ?? false) return false;
      continue;
    }
  }
  return false;
}
// One instance per signed-in page. A closed instance cannot be repopulated
// by a transfer that outlived sign-out.
export class Attachments {
  readonly #items = new Map<string, Blob>();
  readonly #lanes: Promise<void>[] = Array.from({length: 4}, () => Promise.resolve());
  readonly #reads = new Map<string, Promise<void>>();
  #closed = false;

  // Details and the opening snapshot can ask for the same picture together.
  // Let the second check access with the completed first read's ETag.
  async fetch<T>(session: string, digest: string, work: () => Promise<T>): Promise<T> {
    const key = JSON.stringify([session, digest]);
    const previous = this.#reads.get(key);
    const result = previous != null ? previous.then(() => this.run(work)) : this.run(work);
    const done = result.then(() => {}, () => {});
    this.#reads.set(key, done);
    try {
      return await result;
    } finally {
      if (this.#reads.get(key) === done) this.#reads.delete(key);
    }
  }

  close(): void {
    this.#closed = true;
    this.#items.clear();
  }
  check(): void {
    if (this.#closed) throw new Error("Signed out");
  }
  read(session: string, digest: string): Blob | undefined {
    this.check();
    return this.#items.get(JSON.stringify([session, digest]));
  }
  run<T>(work: () => Promise<T>): Promise<T> {
    const lane = this.#lanes.shift() ?? Promise.resolve();
    const result = lane.then(() => {
      this.check();
      return work();
    });
    this.#lanes.push(result.then(() => {}, () => {}));
    return result;
  }
  remember(session: string, { bytes, media, part }: Upload): void {
    this.check();
    if (bytes.length === 0 || bytes.length > cacheLimit) return;
    const key = JSON.stringify([session, part.digest]);
    this.#items.delete(key);
    let size = bytes.length;
    for (const blob of this.#items.values()) size += blob.size;
    for (const [old, blob] of this.#items) {
      if (size <= cacheLimit && this.#items.size < 32) break;
      size -= blob.size;
      this.#items.delete(old);
    }
    this.#items.set(key, new Blob([bytes], { type: media }));
  }
}

export class UnavailablePicture extends Error {}

export async function restore(call: Call, part: T_UploadPart, session: string, cache?: Attachments, progress?: () => void): Promise<Json> {
  const local = cache?.read(session, part.digest);
  const unavailable = (): never => {
    // A late failure after sign-out must still invalidate the whole read.
    cache?.check();
    throw new UnavailablePicture("Attachment unavailable");
  };
  const { reply, data: downloaded } = cache === undefined
    ? { reply: await call(path(part.digest), init()).catch(unavailable), data: undefined }
    : await download((signal) => call(path(part.digest), {
        ...init(signal),
        headers: {
          "matrix-session": session,
          ...(local !== undefined ? { "if-none-match": '"' + part.digest + '"' } : {}),
        },
      }), 30_000, limit, progress).catch(unavailable);
  cache?.check();
  if (reply.status === 401) throw new Error("Signed out");
  const same = local !== undefined && reply.status === 304;
  if (cache !== undefined ? !same && reply.status !== 200 : !reply.ok)
    return unavailable();
  const bytes = new Uint8Array(same ? await local.arrayBuffer() : downloaded ?? await reply.arrayBuffer().catch(unavailable));
  const mimeType = reply.headers.get("content-type");
  if (mimeType === null || bytes.length > limit || (await hash(bytes)) !== part.digest)
    return unavailable();
  cache?.check();
  if (cache !== undefined && !same) cache.remember(session, { part, bytes, media: mimeType });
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
