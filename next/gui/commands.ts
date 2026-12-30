// The commands a worker names by itself. The service says where the newest list
// stands, and only an open conversation reads it. Reading never holds up the
// conversation, and a chosen command leaves as an ordinary prompt.
import { array, record, type T_Summary } from "../crates/service/contract.generated.ts";
import { LATER } from "./held.ts";
import type { Service } from "./service.ts";
import { type Json, shown } from "./wire.ts";

export interface Command {
  readonly name: string;
  readonly description: string;
  /** Why it cannot be chosen here. */
  readonly held?: string;
}
const CARRIED = new Set([
  "skills",
  "status",
  "review",
  "review-branch",
  "review-commit",
  "compact",
]);
const REASONS: ReadonlyMap<string, string> = new Map([
  ["logout", "This would sign the account out"],
  ["mcp", "This could change a sign-in"],
  ["rename", "Use Rename in the session menu"],
]);
const LIMIT = 500;

/** Those that work first, each part in the order of the worker. */
export function commands(update: unknown): readonly Command[] {
  const named = record(update) ? update["availableCommands"] : undefined;
  const all = new Map<string, Command>();
  for (const row of array(named) ? named.slice(0, LIMIT) : []) {
    const name = record(row) ? row["name"] : undefined;
    if (!record(row) || typeof name !== "string" || !/^[^\s\p{C}/]{1,128}$/u.test(name)) continue;
    const text = row["description"];
    const description = typeof text === "string" ? text.slice(0, 512) : "";
    const free = CARRIED.has(name) || name.startsWith("$");
    all.set(name, {
      name,
      description,
      ...(free ? {} : { held: REASONS.get(name.toLowerCase()) ?? LATER }),
    });
  }
  const rows = [...all.values()];
  return [
    ...rows.filter((row) => row.held === undefined),
    ...rows.filter((row) => row.held !== undefined),
  ];
}

// The original autocomplete has no disabled variant. Preserve the worker's
// input descriptors and order, but supply only commands the service offers.
export function completionUpdate(update: Json, offered: boolean): Json {
  const rows = update["availableCommands"];
  const enabled = new Set(commands(update).filter((item) => item.held === undefined).map((item) => item.name));
  const availableCommands = offered && array(rows)
    ? rows.slice(0, LIMIT).filter((item) => record(item) &&
        typeof item["name"] === "string" && enabled.has(item["name"]))
    : [];
  return { ...update, availableCommands };
}

interface Kept {
  /** Of the list that is shown or being read. */
  position: number;
  shown: readonly Command[] | string;
}
export class Commands {
  readonly #kept = new Map<string, Kept>();
  readonly #service: Service;
  readonly #changed: (session: string) => void;
  constructor(service: Service, changed: (session: string) => void) {
    this.#service = service;
    this.#changed = changed;
  }

  show({ session, commands: position }: T_Summary, open: boolean): Json {
    // An older service, or a provider without commands.
    if (position === undefined) return {};
    if (position === 0) return { next_commands: "The agent has not reported its commands yet" };
    let kept = this.#kept.get(session);
    if (kept === undefined) {
      kept = { position: 0, shown: "Reading the commands of the agent" };
      this.#kept.set(session, kept);
    }
    if (open && kept.position !== position) {
      kept.position = position;
      const current = kept;
      this.#read(session, current, position).catch(() => {
        // A closing page may reject the notification. Permit a fresh read.
        if (current.position === position) current.position = 0;
      });
    }
    return { next_commands: kept.shown };
  }

  async #read(session: string, kept: Kept, position: number): Promise<void> {
    let found: readonly Command[] | undefined;
    try {
      const page = await this.#service.transcript(session, { after: position - 1, limit: 1 });
      const [frame] = page.events;
      const result = frame === undefined ? undefined : shown(session, frame);
      if (result?.tag === "envelope" && result.envelope.kind === "update")
        found = commands(result.envelope.update);
    } catch {
      /* Read again with the next change of the session. */
    }
    // A newer list is already being read.
    if (kept.position !== position) return;
    if (found !== undefined) kept.shown = found;
    else if (typeof kept.shown === "string") kept.shown = "The commands could not be read";
    this.#changed(session);
    // Only after that row, which would otherwise ask again at once.
    if (found === undefined) kept.position = 0;
  }
}
