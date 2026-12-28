// From which sessions the texts come that the person translates. The page names
// only their words, and the service deletes a translation with its last session.
import { array, record } from "../crates/service/contract.generated.ts";
import type { Json } from "./wire.ts";

/** Documents that stay known, the last ones first to be asked for. */
const MOST = 200;
const CHARACTERS = 32 * 1024 * 1024;
/** As many as the service takes for one text. */
const SESSIONS = 16;
/** The page takes quote marks and line breaks out of a block. */
const plain = (text: string): string => text.replace(/[\s>]+/g, "");

export class Origins {
  readonly #texts = new Map<string, { readonly session: string; readonly text: string }>();
  #size = 0;

  note(session: string, text: string): void {
    const kept = plain(text);
    const key = session + "\n" + kept;
    if (this.#texts.delete(key)) this.#size -= kept.length;
    this.#texts.set(key, { session, text: kept });
    this.#size += kept.length;
    for (const [oldest, { text: gone }] of this.#texts) {
      if (this.#texts.size <= MOST && this.#size <= CHARACTERS) break;
      this.#texts.delete(oldest);
      this.#size -= gone.length;
    }
  }
  /** What an answer to the page shows of a session. A document names it itself. */
  async observe(answer: Response, session?: string): Promise<void> {
    if (!answer.ok || !(answer.headers.get("content-type") ?? "").includes("json")) return;
    const body: unknown = await answer.clone().json().catch(() => undefined);
    if (!record(body)) return;
    const doc = body["doc"];
    const from = session ?? (record(doc) ? doc["session_id"] : undefined);
    const inner = body["content"];
    if (typeof from !== "string") return;
    for (const text of [body["text"], body["previous_text"], record(inner) ? inner["text"] : undefined])
      if (typeof text === "string" && text !== "") this.note(from, text);
  }
  /** The same question, with the sessions that hold each of its texts. */
  name(body: Json): Json {
    const blocks = body["blocks"];
    if (!array(blocks)) return body;
    return {
      ...body,
      blocks: blocks.map((block) => {
        if (!record(block) || typeof block["en_markdown"] !== "string") return block;
        const text = plain(block["en_markdown"]);
        const found = new Set(
          [...this.#texts.values()].reverse().flatMap((it) => (text !== "" && it.text.includes(text) ? [it.session] : [])),
        );
        return found.size === 0 ? block : { ...block, sessions: [...found].slice(0, SESSIONS) };
      }),
    };
  }
}
