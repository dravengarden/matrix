// The SDK with its two files, and when it starts anew.
import { createHash } from "node:crypto";
import { existsSync } from "node:fs";
import { createTorres, type Torres } from "torres";
import { openaiProvider } from "torres/openai";
import { type Provider, ProviderError } from "torres/provider";
import type { Storage } from "torres/storage";
import { Store } from "torres/store";
import type { T_ReaderDocument } from "../crates/service/preferences/contract.generated.ts";
import { Documents, Full, Large, type Times, weight } from "./documents.ts";
import type { Settings } from "./settings.ts";

const TARGET = "zh-CN";
/** The SDK keeps the blocks of every version it was given, and drops them only
 * when it starts anew. Bytes, see `weight`, that it may hold before that. The
 * unit allows a heap of 224 MiB. */
const HELD = 64 * 1024 * 1024;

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

/** What was spent, from a file that is there. A new one would start at zero, so
 * only a person makes it. */
function record(file: string, log: (line: string) => void): Store | undefined {
  try {
    if (file === ":memory:" || existsSync(file)) return new Store(file);
    log("nothing is translated: the record of spending is missing");
  } catch {
    log("nothing is translated: the record of spending cannot be read");
  }
  return undefined;
}

/** The texts can be lost or removed. What was spent stays beside them, or the
 * limits would start again at zero. */
const apart = (texts: Store, spending: Store): Storage => ({
  wikiDigest: (key) => texts.wikiDigest(key),
  translations: (keys) => texts.translations(keys),
  saveTranslation: (owner, entry, from) => texts.saveTranslation(owner, entry, from),
  baseFor: (document, version) => texts.baseFor(document, version),
  saveVersion: (document, version) => texts.saveVersion(document, version),
  erase: (owner, library) => texts.erase(owner, library),
  collect: (most, busy) => texts.collect(most, busy),
  sizeBytes: () => texts.sizeBytes(),
  startAttempt: (attempt, limits) => spending.startAttempt(attempt, limits),
  settleAttempt: (id, usage, usd) => spending.settleAttempt(id, usage, usd),
  abandonAttempt: (id, started) => spending.abandonAttempt(id, started),
  spent: (account) => spending.spent(account),
  usage: (account, days, newest) => spending.usage(account, days, newest),
  close: async () => {
    await texts.close();
    await spending.close();
  },
});

export class Sdk {
  readonly store: Storage;
  readonly documents: Documents;
  readonly #create: () => Torres;
  readonly #most: number;
  #torres: Torres;
  /** Requests to the provider that run. */
  #asking = 0;
  /** The versions that the SDK was given since its start. */
  readonly #held = new Set<string>();
  #sum = 0;
  #renewing: Promise<void> | undefined;

  constructor(
    settings: Settings, key: string | undefined, wiki: string | undefined,
    log: (line: string) => void, times: Times, most = HELD,
  ) {
    const spending = record(settings.spending, log);
    this.store = apart(new Store(settings.database), spending ?? new Store(":memory:"));
    const provider = this.#counted(key === undefined || spending === undefined
      ? keyless : openaiProvider({ apiKey: key, baseUrl: settings.provider }));
    const { model, price, limits, concurrency } = settings;
    this.#create = () => createTorres({ storage: this.store, provider, model, effort: "none", price, limits, concurrency });
    this.#most = most;
    this.#torres = this.#create();
    const stream = (owner: string, library: string) =>
      this.#torres.openStream({ owner, library, target: TARGET, ...(wiki === undefined ? {} : { wiki }) });
    // A fault in the wiki is one at the start, not at the first document.
    stream("check", "check");
    this.documents = new Documents(stream, times);
  }

  #counted(provider: Provider): Provider {
    const count = (by: number): void => { this.#asking += by; };
    return {
      id: provider.id,
      enforcesOutputCap: provider.enforcesOutputCap,
      async *stream(request) {
        count(1);
        try {
          yield* provider.stream(request);
        } finally {
          count(-1);
        }
      },
    };
  }

  async current(): Promise<Torres> {
    while (this.#renewing !== undefined) await this.#renewing;
    return this.#torres;
  }

  async open(owner: string, asked: T_ReaderDocument): Promise<unknown> {
    const size = weight(asked.source);
    if (size > this.#most / 2) throw new Large();
    const version = createHash("sha256")
      .update(JSON.stringify([owner, asked.library, asked.path, asked.lineage, asked.source])).digest("hex");
    for (;;) {
      await this.current();
      if (this.#held.has(version) || this.#sum + size <= this.#most) break;
      // Those that are read now would fill it again at once.
      if (this.documents.size + size > this.#most / 2) throw new Full();
      this.#renew();
    }
    if (!this.#held.has(version)) this.#sum += size;
    this.#held.add(version);
    return this.documents.open(owner, asked);
  }

  /** Makes room while nobody reads. Only for when nothing is paused: a new
   * start would forget a pause that only a person may end. */
  tidy(): void {
    if (this.#renewing === undefined && this.#asking === 0 && this.documents.size === 0 && this.#sum > this.#most / 4)
      this.#renew();
  }

  /** As after a restart: open documents are opened again, from what is stored.
   * Two at once could pay twice, so the next one waits for the last answers. */
  #renew(): void {
    this.documents.close();
    this.#held.clear();
    this.#sum = 0;
    this.#renewing = this.#torres.close().catch(() => undefined).then(() => {
      this.#torres = this.#create();
      this.#renewing = undefined;
    });
  }

  async close(): Promise<void> {
    // What was asked of the provider is paid for, so it is stored first.
    await (await this.current()).close();
    await this.store.close();
  }
}
