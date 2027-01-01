// The Matrix service is the only caller. The socket's owner decides that, so
// there is no token. Nothing here names a person, a session or a file.
import { createServer, type IncomingMessage, type Server, type ServerResponse } from "node:http";
import { createTorres, type Torres, TorresError } from "torres";
import { openaiProvider } from "torres/openai";
import { type Provider, ProviderError } from "torres/provider";
import { Store } from "torres/store";
import { decodeReaderAgain, decodeReaderDocument, decodeReaderFocus, Refusal } from "../crates/service/preferences/contract.generated.ts";
import { type Document, Documents, Full, type Line, type Times, TIMES } from "./documents.ts";
import { destination, type Settings } from "./settings.ts";

const TARGET = "zh-CN";
/** JSON escapes can make a text longer. */
const BODY = 8 * 1024 * 1024;
const COLLECT_EVERY_MS = 60 * 60_000;
const NAME = /^[0-9a-f]{64}$/;

class Problem extends Error {
  readonly status: number;
  constructor(status: number) {
    super(`status ${String(status)}`);
    this.status = status;
  }
}

/** Without a key nothing can be asked, and what was deleted must still go. */
const keyless: Provider = {
  id: "openai",
  enforcesOutputCap: true,
  // oxlint-disable-next-line require-yield
  async *stream() {
    await Promise.resolve();
    throw new ProviderError("authentication", "no key", false);
  },
};

async function body(request: IncomingMessage): Promise<unknown> {
  const parts: Buffer[] = [];
  let size = 0;
  for await (const part of request) {
    if (!Buffer.isBuffer(part)) throw new Problem(400);
    size += part.length;
    if (size > BODY) throw new Problem(413);
    parts.push(part);
  }
  try {
    return JSON.parse(Buffer.concat(parts).toString("utf8"));
  } catch {
    throw new Problem(400);
  }
}
function known<T>(decoded: T | Refusal): T {
  if (decoded instanceof Refusal) throw new Problem(400);
  return decoded;
}
const micros = (usd: number): number => Math.max(0, Math.round(usd * 1e6));

function status(error: unknown): number {
  if (error instanceof Problem) return error.status;
  if (error instanceof Full) return 429;
  if (!(error instanceof TorresError)) return 500;
  switch (error.code) {
    case "input": return 422;
    case "cancelled":
    case "erased": return 404;
    case "closed":
    case "storage": return 503;
  }
}

export interface Companion {
  readonly server: Server;
  close(): Promise<void>;
}

export function companion(
  settings: Settings, key: string | undefined, wiki: string | undefined,
  log: (line: string) => void, times: Times = TIMES,
): Companion {
  // The database holds the text of documents.
  process.umask(0o077);
  const store = new Store(settings.database);
  const torres: Torres = createTorres({
    storage: store,
    provider: key === undefined ? keyless : openaiProvider({ apiKey: key, baseUrl: settings.provider }),
    model: settings.model,
    effort: "none",
    price: settings.price,
    limits: settings.limits,
    concurrency: settings.concurrency,
  });
  const stream = (owner: string, library: string) =>
    torres.openStream({ owner, library, target: TARGET, ...(wiki === undefined ? {} : { wiki }) });
  // A fault in the wiki is one at the start, not at the first document.
  stream("check", "check");
  const documents = new Documents(stream, times);
  const host = destination(settings);

  function follow(document: Document, response: ServerResponse): void {
    response.writeHead(200, { "content-type": "text/event-stream", "cache-control": "no-store" });
    const line: Line = { write: (text) => response.write(text), end: () => { response.destroy(); } };
    response.on("drain", () => { document.drained(line); });
    response.on("close", () => { document.disconnect(line); });
    document.connect(line);
  }

  async function route(request: IncomingMessage, response: ServerResponse): Promise<void> {
    const { pathname, searchParams } = new URL(request.url ?? "/", "http://translator");
    const answer = (code: number, value?: unknown): void => {
      response.writeHead(code, value === undefined ? {} : { "content-type": "application/json" });
      response.end(value === undefined ? undefined : JSON.stringify(value));
    };
    const what = `${request.method ?? ""} ${pathname}`;
    if (what === "GET /v1/usage") {
      const { spent, stopped, model } = await torres.usage();
      const { dailyUsd, monthlyUsd } = settings.limits;
      return answer(200, {
        destination: host, model_name: model, ...(stopped === null ? {} : { stopped }),
        day_micros: micros(spent.dayUsd), day_limit_micros: micros(dailyUsd),
        month_micros: micros(spent.monthUsd), month_limit_micros: micros(monthlyUsd),
      });
    }
    const owner = request.headers["x-torres-owner"];
    if (typeof owner !== "string" || !NAME.test(owner)) throw new Problem(400);
    if (what === "DELETE /v1/documents") {
      const library = searchParams.get("library") ?? "";
      if (!NAME.test(library)) throw new Problem(400);
      documents.forget(owner, library);
      return answer((await torres.erase(library, owner)) ? 204 : 503);
    }
    if (what === "POST /v1/translations") {
      // A person agreed to one destination. Settings that differ send nothing.
      if (request.headers["x-destination"] !== host) throw new Problem(403);
      return answer(200, await documents.open(owner, known(decodeReaderDocument(await body(request)))));
    }
    const [, id = "", action = ""] = /^\/v1\/translations\/([0-9a-f]{32})(?:\/(events|focus|retranslate))?$/.exec(pathname) ?? [];
    const document = documents.find(owner, id);
    const reader = searchParams.get("reader");
    switch (`${request.method ?? ""} ${action}`) {
      case "GET events":
        if (document?.reader !== reader || document === undefined) throw new Problem(404);
        return follow(document, response);
      case "PUT focus": {
        const focus = known(decodeReaderFocus(await body(request)));
        if (document?.reader !== focus.reader) throw new Problem(404);
        document.focus(focus, focus.seq);
        return answer(204);
      }
      case "POST retranslate": {
        const { units } = known(decodeReaderAgain(await body(request)));
        if (document === undefined) throw new Problem(404);
        document.retranslate(units);
        return answer(204);
      }
      case "DELETE ":
        if (document?.reader === reader) document?.close(new TorresError("cancelled"));
        return answer(204);
      default:
        throw new Problem(404);
    }
  }

  const server = createServer((request, response) => {
    route(request, response).catch((error: unknown) => {
      const code = status(error);
      if (code >= 500) log(`a request failed: ${error instanceof TorresError ? error.code : "internal"}`);
      if (response.headersSent) response.destroy();
      else response.writeHead(code).end();
    });
  });
  // The caller ends what it does not want, and a stream is long.
  server.requestTimeout = 60_000;
  let said: string | null = null;
  const watch = setInterval(() => {
    torres.usage().then(({ stopped }) => {
      if (stopped !== said) log(stopped === null ? "translation goes on" : `translation pauses: ${stopped}`);
      said = stopped;
    }, () => undefined);
  }, times.look);
  const collect = (): void => {
    store.collect(settings.max_database_mb * 1024 * 1024, documents.busy()).then(
      (fits) => { if (!fits) log("the database is above its limit"); },
      () => { log("old translations could not be removed"); },
    );
  };
  collect();
  const collector = setInterval(collect, COLLECT_EVERY_MS);

  return {
    server,
    async close(): Promise<void> {
      clearInterval(watch);
      clearInterval(collector);
      server.close();
      documents.close();
      server.closeAllConnections();
      // What was asked of the provider is paid for, so it is stored first.
      await torres.close();
      await store.close();
    },
  };
}
