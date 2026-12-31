// The files of a session's checkout, in the shapes the present views read.
// Nothing here writes, and nothing is a page of this origin: a picture becomes
// a value in memory, everything else is text.
import {
  decodeFileBlobAsk, decodeFileBlob,
  decodeLogAsk, decodeLogPage, decodeCommitAsk, decodeCommitInfo, decodePatchAsk,
  decodeChanges,
  decodeChangesAsk,
  decodeDiffAsk,
  decodeFileAsk,
  decodeFileDiff,
  decodeFilePart,
  decodeTree,
  decodeTreeAsk,
  Refusal,
  type T_Changes,
  type T_FileDiff,
  type T_FilePart,
  type T_Tree,
} from "../crates/service/contract.generated.ts";
import { contentSearch } from "./contentSearch.ts";
import { extensionRead } from "./extensions.ts";
import type { Found, Read, Service } from "./service.ts";

/** What the service offers for one session. */
export interface Offered {
  readonly tree: boolean;
  readonly changes: boolean;
  readonly pulls?: boolean;
  readonly extensions?: boolean;
  readonly repository?: boolean;
  readonly worktree?: string;
}
const PARALLEL = 2;
/** The list and the count beside it are asked for together. */
const SAME_MS = 1500;
const BASE = "refs/matrix/session-bases/";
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
interface List {
  readonly key: string;
  readonly at: number;
  readonly value: Promise<T_Changes>;
}
interface Picture {
  readonly key: string;
  readonly revision: string;
  readonly base64: string;
}

/** The addresses above, for a new session. Every other one stays refused. */
export function checkoutRead(path: string): { session: string; what: string } | undefined {
  const found =
    /^\/api\/(?:code\/sessions\/(n-[^/]+)\/(manifest|tree|file|file-blob|file-raw|search|content-search|changes|diff|checks|repository|commit|commit-diff|extensions(?:\/resources)?)|sessions\/(n-[^/]+)\/(artifacts\/tree|artifacts\/file|specs))$/.exec(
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
  /** The last lists, also for the old name of a renamed file. */
  #lists: List[] = [];
  constructor(
    service: Service,
    offered: (session: string) => Offered,
    names: (session: string, query: string) => Promise<Found>,
  ) {
    this.#service = service;
    this.#names = names;
    this.#offered = offered;
  }

  extensions(session: string): boolean {
    return this.#offered(session).extensions === true;
  }

  repository(session: string): boolean {
    return this.#offered(session).repository === true;
  }

  async #history({ session, query, what, signal }: Question): Promise<Response> {
    if (what === "repository") {
      const after = query.get("after");
      const ask = decodeLogAsk({ session, ...(after === null ? {} : { after }) });
      if (ask instanceof Refusal) return refuse(422, "Invalid history cursor");
      const page = await this.#ask("/v1/repository/log", ask, decodeLogPage, signal);
      return Response.json({
        apiVersion: 1,
        commits: page.commits.map(({ date, ...row }) => ({
          ...row, authoredAt: date,
          decorations: row.oid === page.head ? [(page.branch != null && page.branch !== "") ? "HEAD -> " + page.branch : "HEAD"] : [],
        })),
        historyTruncated: page.truncated,
        worktrees: (page.worktrees ?? []).map((tree) => ({
          ...tree, current: tree.path === this.#offered(session).worktree,
          bare: false, detached: tree.branch === undefined,
        })),
      });
    }
    const oid = query.get("oid");
    if (what === "commit") {
      const ask = decodeCommitAsk({ session, oid });
      if (ask instanceof Refusal) return refuse(422, "Invalid commit");
      const row = await this.#ask("/v1/repository/commit", ask, decodeCommitInfo, signal);
      if (row.oid !== oid) return refuse(502, "The Machine returned another commit");
      return Response.json({
        apiVersion: 1, oid, author: row.author, authorEmail: row.email,
        authoredAt: row.date, parents: row.parents, message: row.message,
        files: row.files, filesTruncated: row.truncated,
      });
    }
    const path = query.get("path");
    const ask = decodePatchAsk({ session, oid, path });
    if (ask instanceof Refusal) return refuse(422, "Invalid commit path");
    const diff = await this.#ask("/v1/repository/patch", ask, decodeFileDiff, signal);
    if (diff.mark !== oid) return refuse(502, "The Machine returned another patch");
    const first = diff.text.search(/^@@ /m);
    const lines = first < 0 ? [] : diff.text.slice(first).split("\n");
    return Response.json({ apiVersion: 1, path, revision: oid, text: diff.text,
      added: lines.filter((line) => line.startsWith("+")).length,
      removed: lines.filter((line) => line.startsWith("-")).length,
      limited: diff.limited, truncated: diff.limited,
    });
  }

  async answer(question: Question): Promise<Response> {
    const { what, session } = question;
    const empty = EMPTY[what];
    try {
      if (what === "file-blob") {
        const ask = decodeFileBlobAsk({session,path:question.query.get("path")});
        if (ask instanceof Refusal || !this.repository(session)) return refuse(409, "Blob unavailable");
        const result = await this.#ask("/v1/repository/file-blob",ask,decodeFileBlob,question.signal);
        if (result.path !== ask.path) return refuse(502, "File changed");
        return Response.json(result,{headers:{"cache-control":"no-store"}});
      }
      if (what === "extensions" || what === "extensions/resources") {
        if (!this.extensions(session)) return refuse(409, "Extensions are unavailable here");
        return await this.#slot(() => extensionRead(this.#service, question, this.#offered(session).pulls === true));
      }
      if (what === "repository" || what === "commit" || what === "commit-diff") {
        if (this.repository(session)) return await this.#history(question);
        if (what !== "repository") return refuse(409, "History is unavailable here");
      }
      if (empty !== undefined) return Response.json(empty);
      if (what === "manifest") return await this.#manifest(question);
      if (what === "changes" || what === "diff") {
        if (!this.#offered(session).changes) return refuse(409, "Changes are not available here");
        return await (what === "diff" ? this.#diff(question) : this.#changes(question));
      }
      if (!this.#offered(session).tree) return refuse(409, "Files are not available here");
      if (what === "content-search") {
        return await contentSearch(question.query,question.signal,
          path => this.#directory(session,path,question.signal),
          path => this.#part(question,path));
      }
      if (what === "search") return await this.#search(question);
      if (what.endsWith("tree")) return await this.#tree(question);
      return await this.#file(question);
    } catch (error) {
      question.signal.throwIfAborted();
      if (error instanceof Refused) return refuse(error.status, error.message);
      throw error;
    }
  }

  async #manifest({ session }: Question): Promise<Response> {
    // Of the comparison the page shows, or of the last commit at first.
    let list: T_Changes | undefined;
    if (this.#offered(session).changes) {
      const shown = this.#lists.findLast((one) => one.key.endsWith(" " + session));
      // Let the page retain its count on failure. Zero means a verified clean checkout.
      list = await this.#list(session, shown?.key.startsWith("base") === true);
    }
    return Response.json({
      apiVersion: 1,
      provider: "worktree",
      revision: list?.revision ?? "files",
      project: "",
      changeCount: list?.entries.length ?? 0,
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

  #list(session: string, base: boolean): Promise<T_Changes> {
    const key = (base ? "base " : "head ") + session;
    const known = this.#lists.find((one) => one.key === key);
    if (known !== undefined && Date.now() - known.at < SAME_MS) return known.value;
    const ask = decodeChangesAsk({ session, base });
    if (ask instanceof Refusal) return Promise.reject(new Refused(404, "Not available"));
    // Several views wait for it, so no single one of them can end it.
    const signal = new AbortController().signal;
    const value = this.#ask<T_Changes>("/v1/changes", ask, decodeChanges, signal);
    const list: List = { key, at: Date.now(), value };
    this.#lists = [...this.#lists.filter((one) => one.key !== key), list].slice(-4);
    value.catch(() => {
      this.#lists = this.#lists.filter((one) => one !== list);
    });
    return value;
  }

  async #changes({ session, query }: Question): Promise<Response> {
    const comparison = query.get("comparison");
    const start = BASE + session;
    if (comparison !== null && comparison !== start) return refuse(404, "Unknown comparison");
    const list = await this.#list(session, comparison !== null);
    if (comparison !== null && !list.base) return refuse(404, "Unknown comparison");
    return Response.json({
      apiVersion: 1,
      revision: list.revision,
      changes: list.entries.map(({ path, old, status, added, removed, mark }) => ({
        path,
        ...(old === undefined ? {} : { oldPath: old }),
        status,
        staged: false,
        // This checkout exposes a single working tree against HEAD, with
        // no separately addressable index. Use the working-tree lane.
        unstaged: comparison === null,
        fingerprint: mark,
        ...(added === undefined ? {} : { additions: added }),
        ...(removed === undefined ? {} : { deletions: removed }),
      })),
      truncated: list.truncated,
      hiddenCount: list.hidden,
      ...(comparison === null ? {} : { comparison }),
      ...(list.base
        ? { defaultComparison: start, comparisons: [{ reference: start, label: "Start of this session" }] }
        : { comparisons: [] }),
      fetchAvailable: false,
    });
  }

  async #diff({ session, query, signal }: Question): Promise<Response> {
    const path = query.get("path") ?? "";
    const comparison = query.get("comparison");
    const base = comparison !== null;
    if (base && comparison !== BASE + session) return refuse(404, "Unknown comparison");
    const key = (base ? "base " : "head ") + session;
    const list = await this.#lists.find((one) => one.key === key)?.value.catch(() => undefined);
    const old = list?.entries.find((entry) => entry.path === path)?.old;
    const ask = decodeDiffAsk({
      session,
      path,
      ...(old === undefined ? {} : { old }),
      base,
      context: Number(query.get("context") ?? "3"),
      whitespace: query.get("showWhitespace") !== "false",
    });
    if (ask instanceof Refusal) return refuse(404, "This change cannot be shown");
    const diff = await this.#ask<T_FileDiff>("/v1/diff", ask, decodeFileDiff, signal);
    // Lines before the first hunk are its header.
    const lines = diff.text.slice(Math.max(0, diff.text.indexOf("\n@@"))).split("\n");
    return Response.json({
      apiVersion: 1,
      path,
      revision: diff.mark,
      changeFingerprint: diff.mark,
      text: diff.text,
      added: lines.filter((line) => line.startsWith("+")).length,
      removed: lines.filter((line) => line.startsWith("-")).length,
      truncated: diff.limited,
      limited: diff.limited,
    });
  }

  async #search({ session, query }: Question): Promise<Response> {
    const { files, notice } = await this.#names(session, query.get("q") ?? "");
    return notice === undefined
      ? Response.json({ apiVersion: 1, files })
      : refuse(503, notice);
  }

  #directory(session: string, path: string, signal: AbortSignal): Promise<T_Tree> {
    const ask = decodeTreeAsk({ session, path });
    if (ask instanceof Refusal) throw new Refused(404, "This name cannot be shown");
    return this.#ask<T_Tree>("/v1/tree", ask, decodeTree, signal);
  }

  async #tree({ session, what, query, signal }: Question): Promise<Response> {
    const artifact = what === "artifacts/tree";
    const path = query.get(artifact ? "root" : "path") ?? "";
    const tree = await this.#directory(session,path,signal);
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
    return this.#slot(async () => {
      for (let again = 0; ; again++) {
        signal.throwIfAborted();
        const read: Read<T> = await this.#service.read(path, ask, decode);
        if (read.tag === "ok") return read.value;
        // Another page of this person can have the same session open.
        if (read.status !== 429 || again === 2) throw new Refused(read.status, read.reason);
        await new Promise((resolve) => setTimeout(resolve, 400 * (again + 1)));
      }
    });
  }

  // Inventory, pull requests and local Git all use the Machine's same
  // limited checkout channel. A slow discovery must not crowd out history.
  async #slot<T>(run: () => Promise<T>): Promise<T> {
    if (this.#running >= PARALLEL) await new Promise<void>((next) => this.#waiting.push(next));
    else this.#running++;
    try {
      return await run();
    } finally {
      const next = this.#waiting.shift();
      if (next === undefined) this.#running--;
      else next();
    }
  }
}
