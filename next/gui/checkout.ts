// The files of a session's checkout, in the shapes the present views read.
// Nothing here writes, and nothing is a page of this origin: a picture becomes
// a value in memory, everything else is text.
import {
  decodeFileAsk,
  decodeFilePart,
  decodeTree,
  decodeTreeAsk,
  Refusal,
  type T_FilePart,
  type T_Tree,
} from "../crates/service/contract.generated.ts";
import type { Found, Read, Service } from "./service.ts";

/** What the service offers for one session. */
export interface Offered {
  readonly tree: boolean;
}
const PARALLEL = 2;
const ARTIFACT_BYTES = 512 * 1024;
/** The present views ask for these too. The new service has none of them. */
const EMPTY: Readonly<Record<string, object>> = {
  checks: { apiVersion: 1, allowed: false, runnable: false, declared: [], runs: [] },
  repository: { apiVersion: 1, commits: [], historyTruncated: false, worktrees: [] },
  specs: {
    available: false,
    vasco_version: null,
    diagnostic: null,
    pinned_spec_id: null,
    active_spec_id: null,
    worktree_changes: [],
    active_changes: [],
    living_specs: [],
    closed_snapshot: null,
  },
};

const refuse = (status: number, reason: string): Response =>
  Response.json({ error: reason, code: null }, { status });
class Refused extends Error {
  readonly status: number;
  constructor(status: number, reason: string) {
    super(reason);
    this.status = status;
  }
}

export interface Question {
  readonly session: string;
  /** Behind `/api/code/sessions/ID/` or `/api/sessions/ID/`. */
  readonly what: string;
  readonly query: URLSearchParams;
  readonly signal: AbortSignal;
}
interface Picture {
  readonly key: string;
  readonly revision: string;
  readonly base64: string;
}

/** The addresses above, for a new session. Every other one stays refused. */
export function checkoutRead(path: string): { session: string; what: string } | undefined {
  const found =
    /^\/api\/(?:code\/sessions\/(n-[^/]+)\/(manifest|tree|file|file-raw|search|changes|checks|repository)|sessions\/(n-[^/]+)\/(artifacts\/tree|artifacts\/file|specs))$/.exec(
      path,
    );
  const session = found?.[1] ?? found?.[3];
  const what = found?.[2] ?? found?.[4];
  return session === undefined || what === undefined ? undefined : { session, what };
}

export class Checkout {
  readonly #service: Service;
  readonly #offered: (session: string) => Offered;
  readonly #names: (session: string, query: string) => Promise<Found>;
  #running = 0;
  readonly #waiting: (() => void)[] = [];
  /** The last picture. A view asks for it again every few seconds. */
  #picture: Picture | undefined;
  constructor(
    service: Service,
    offered: (session: string) => Offered,
    names: (session: string, query: string) => Promise<Found>,
  ) {
    this.#service = service;
    this.#names = names;
    this.#offered = offered;
  }

  async answer(question: Question): Promise<Response> {
    const { what, session } = question;
    const empty = EMPTY[what];
    if (empty !== undefined) return Response.json(empty);
    try {
      if (what === "manifest") return this.#manifest();
      if (what === "changes")
        return Response.json({
          apiVersion: 1,
          revision: "",
          changes: [],
          truncated: false,
          comparisons: [],
          fetchAvailable: false,
        });
      if (!this.#offered(session).tree) return refuse(409, "Files are not available here");
      if (what === "search") return await this.#search(question);
      if (what.endsWith("tree")) return await this.#tree(question);
      return await this.#file(question);
    } catch (error) {
      question.signal.throwIfAborted();
      if (error instanceof Refused) return refuse(error.status, error.message);
      throw error;
    }
  }

  #manifest(): Response {
    return Response.json({
      apiVersion: 1,
      provider: "worktree",
      revision: "files",
      project: "",
      changeCount: 0,
      bufferMode: "unavailable",
      language: {
        provider: "",
        state: "unavailable",
        diagnostics: false,
        inlayHints: false,
        semanticTokens: false,
        hover: false,
        navigation: false,
        outline: false,
      },
    });
  }

  async #search({ session, query }: Question): Promise<Response> {
    const { files, notice } = await this.#names(session, query.get("q") ?? "");
    return notice === undefined
      ? Response.json({ apiVersion: 1, files })
      : refuse(503, notice);
  }

  async #tree({ session, what, query, signal }: Question): Promise<Response> {
    const artifact = what === "artifacts/tree";
    const path = query.get(artifact ? "root" : "path") ?? "";
    const ask = decodeTreeAsk({ session, path });
    if (ask instanceof Refusal) return refuse(404, "This name cannot be shown");
    const tree = await this.#ask<T_Tree>("/v1/tree", ask, decodeTree, signal);
    const within = path === "" ? "" : path + "/";
    const entries = tree.entries.map(({ name, directory }) =>
      artifact
        ? {
            path: within + name,
            name,
            kind: directory ? "dir" : "file",
            size: null,
            mtime_ms: null,
            mime_hint: null,
          }
        : { name, path: within + name, kind: directory ? "directory" : "file", ignored: false },
    );
    return Response.json(
      artifact
        ? { root: path, entries, truncated: tree.truncated, total_count: null }
        : { apiVersion: 1, path, revision: "", entries, truncated: tree.truncated },
    );
  }

  async #file(question: Question): Promise<Response> {
    const { what, query } = question;
    const path = query.get("path") ?? "";
    const cursor = /^(\d{1,9}):([\da-f-]{1,128})$/.exec(query.get("cursor") ?? "");
    if (cursor === null && query.has("cursor")) return refuse(409, "The file has changed");
    const first = await this.#part(question, path, cursor?.[1], cursor?.[2]);
    const picture = first.media !== undefined;
    if (what === "file") {
      if (picture || first.binary === true) return refuse(415, "This file is not text");
      return Response.json({
        apiVersion: 1,
        path,
        size: first.size,
        revision: first.revision,
        text: first.text,
        truncated: first.next !== undefined || first.limited === true,
        limited: first.limited === true,
        ...(first.next === undefined
          ? {}
          : { nextCursor: `${String(first.next)}:${first.revision}` }),
      });
    }
    const all = picture ? await this.#whole(question, path, first) : first.text;
    // Markup is shown as a picture only, never as a document.
    const drawing = /\.svg$/i.test(path) && !picture && first.binary !== true;
    if (what === "file-raw") {
      if (!picture && !drawing) return refuse(415, "This file is not a picture");
      const bytes = picture ? Uint8Array.from(atob(all), (c) => c.charCodeAt(0)) : all;
      return new Response(bytes, { headers: { "content-type": first.media ?? "image/svg+xml" } });
    }
    let text = all;
    let next = picture ? undefined : first.next;
    while (next !== undefined && text.length < ARTIFACT_BYTES) {
      const part = await this.#part(question, path, String(next), first.revision);
      text += part.text;
      next = part.next;
    }
    return Response.json({
      path,
      name: path.split("/").at(-1),
      kind: "file",
      size: first.size,
      mtime_ms: null,
      mime_hint: first.media ?? (first.binary === true ? "application/octet-stream" : "text/plain"),
      truncated: next !== undefined || first.limited === true,
      ...(picture
        ? { encoding: "base64", base64: text }
        : first.binary === true
          ? { encoding: "binary" }
          : { encoding: "utf8", text }),
    });
  }

  #part(
    { session, signal }: Question,
    path: string,
    offset?: string,
    revision?: string,
  ): Promise<T_FilePart> {
    const ask = decodeFileAsk({
      session,
      path,
      ...(offset === undefined ? {} : { offset: Number(offset) }),
      ...(revision === undefined ? {} : { revision }),
    });
    if (ask instanceof Refusal) throw new Refused(404, "This name cannot be shown");
    return this.#ask<T_FilePart>("/v1/file", ask, decodeFilePart, signal);
  }

  async #whole(question: Question, path: string, first: T_FilePart): Promise<string> {
    const key = question.session + "\n" + path;
    if (this.#picture?.key === key && this.#picture.revision === first.revision)
      return this.#picture.base64;
    const parts = [atob(first.text)];
    let next = first.next;
    while (next !== undefined) {
      const part = await this.#part(question, path, String(next), first.revision);
      parts.push(atob(part.text));
      next = part.next;
    }
    const base64 = btoa(parts.join(""));
    this.#picture = { key, revision: first.revision, base64 };
    return base64;
  }

  async #ask<T extends object>(
    path: string,
    ask: object,
    decode: (raw: unknown) => T | Refusal,
    signal: AbortSignal,
  ): Promise<T> {
    if (this.#running >= PARALLEL) await new Promise<void>((next) => this.#waiting.push(next));
    else this.#running++;
    try {
      for (let again = 0; ; again++) {
        signal.throwIfAborted();
        const read: Read<T> = await this.#service.read(path, ask, decode);
        if (read.tag === "ok") return read.value;
        // Another page of this person can have the same session open.
        if (read.status !== 429 || again === 2) throw new Refused(read.status, read.reason);
        await new Promise((resolve) => setTimeout(resolve, 400 * (again + 1)));
      }
    } finally {
      const next = this.#waiting.shift();
      if (next === undefined) this.#running--;
      else next();
    }
  }
}
