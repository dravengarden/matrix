import { isTruthy } from "./truth.ts";
// The original page falls back to sessions[0] as soon as the device list
// paints. Keep a link in this tab until the page has selected its own row.
// Neither the link nor a storage entry is evidence for sending.
import { array, record } from "../crates/service/contract.generated.ts";
import { authored, capture, forgetTargets, matchesPrompt, watchOutbox } from "./outboxTarget.ts";
import { guardSend, screen, watchPrompt } from "../install/prompt-guard.ts";
import type { Json } from "./wire.ts";

const TAB = "matrix:tab-session";
const notFound = "Conversation not found";

function pending(id: string, missing: boolean): Json {
  return {
    id, provider: "", cwd: "", title: missing ? notFound : "Opening conversation",
    status: "exited", history_unavailable: missing ? notFound : "Opening conversation",
  };
}

// The sign-in callback lands on /. Resolve the same tab before either the
// first history request or the original page can select a different row.
export function openingSession(url: URL, tab: string | null = lastTab()): string | undefined {
  const link = url.searchParams.get("session");
  const id = link ?? (url.hash === "" ? tab : null);
  return id !== null && /^n-[A-Za-z0-9_-]{1,126}$/.test(id) ? id : undefined;
}

export class PromptTarget {
  readonly #listed = new Set<string>();
  #opening: string | undefined;
  #current: string | undefined;
  readonly #expected = new Map<string, { source: string; live: boolean }[]>();
  readonly #bound = new Map<string, string>();
  #received = false;
  #frame = 0;
  #picks = 0;
  #steer: { id: string; text: string | undefined } | undefined;

  /** What this device kept of the last live list, while the service is away. */
  kept: (() => { readonly dataset: string; readonly rows: readonly Json[] } | undefined) | undefined;
  #shelf: { readonly dataset: string; readonly rows: ReadonlySet<string> } | undefined;
  readonly #dataset: () => unknown;
  readonly #ledger: () => string | undefined;
  constructor(dataset: () => unknown, ledger: () => string | undefined = () => undefined) { this.#dataset = dataset; this.#ledger = ledger; }

  start(refused: () => void): void {
    const url = new URL(location.href);
    const id = openingSession(url);
    if (id !== undefined) {
      this.#opening = id;
      remember(id);
      if (!url.searchParams.has("session")) {
        url.searchParams.set("session", id);
        history.replaceState(history.state, "", url);
      }
    }
    // Reload may cancel the frame between painting a new fork and
    // remembering its identity. Save only the fully selected reader.
    window.addEventListener("pagehide", () => {
      if (this.#opening !== undefined) return;
      const shown = screen();
      if ((shown != null && shown !== "") && this.#listed.has(shown)) remember(shown);
    });
    for (const event of ["offline", "matrix-new-access"]) window.addEventListener(event, () => this.#schedule());
    // A choice by the search or a key supersedes the initial navigation like a
    // press on a row. Else the page would go back to the link it opened with.
    window.addEventListener("matrix-chosen", event => {
      if (!(event instanceof CustomEvent) || event.detail === this.#opening) return;
      this.#opening = undefined;
      this.#schedule();
    });
    watchOutbox();
    watchPrompt(() => this.#ready(), refused, () => this.#schedule(), () => {
      // A person choosing a row supersedes the initial navigation.
      this.#opening = undefined;
      this.#schedule();
    }, (id, text, steer) => {
      // A canceled choice may never reach the delivery endpoint. Guard
      // only that message, never an unrelated Continue or session command.
      this.#steer = steer ? { id, text } : undefined;
      if (steer || text === undefined) return;
      const dataset = this.#owner();
      if (typeof dataset === "string" && (!this.#received || !navigator.onLine))
        void capture(dataset, id, text, () => this.#owner() === dataset, this.#ledger()).catch(() => undefined);
    }, () => this.#received && navigator.onLine);
    this.#schedule();
  }

  reset(signedOut = false): void {
    // Reading the fork response can outlive its line. Keep the receipt
    // for the matching question, but revoke its permission to post.
    for (const forks of this.#expected.values()) for (const fork of forks) fork.live = false;
    this.#bound.clear();
    this.#shelf = undefined;
    if (signedOut) {
      this.#expected.clear();
      this.#listed.clear();
      this.#steer = undefined;
      forgetTargets();
    }
    this.#received = false;
    this.#picks = 0;
    this.#schedule();
  }

  #ready(): string | undefined {
    const id = screen();
    return this.#opening === undefined && id !== undefined && id === this.#current && this.#known(id) ? id : undefined;
  }

  // A page that starts without the service has no live list. The rows this
  // device kept let the page store a message for one of them. Only a live
  // list permits the submission itself, see permits().
  #away(): { readonly dataset: string; readonly rows: ReadonlySet<string> } | undefined {
    if (this.#received) return;
    const kept = this.#shelf != null ? undefined : this.kept?.();
    if (kept != null) this.#shelf = { dataset: kept.dataset, rows: new Set(kept.rows.filter(writable).map(row => String(row["id"]))) };
    return this.#shelf;
  }
  #known(id: string): boolean {
    return this.#listed.has(id) || this.#away()?.rows.has(id) === true;
  }
  #owner(): unknown {
    return this.#dataset() ?? this.#away()?.dataset;
  }

  // One confirmed fork receipt admits one automatic question. Concurrent
  // clicks can create different forks or reuse the same one.
  expectReview(source: string, child: string, live: boolean): void {
    this.#expected.set(child, [...(this.#expected.get(child) ?? []), { source, live }]);
  }

  bindReview(message: Json): "submit" | "draft" | undefined {
    const id = message["session_id"];
    const op = message["cmid"];
    if (message["type"] !== "submit" || typeof id !== "string" || typeof op !== "string" ||
        !/^(review|explain)-/.test(op) || typeof message["text"] !== "string") return;
    const fork = this.#expected.get(id)?.shift();
    if (fork == null) return;
    if (!isTruthy(this.#expected.get(id)?.length)) this.#expected.delete(id);
    if (!fork.live) return "draft";
    if (this.#opening === fork.source) this.#opening = undefined;
    this.#bound.set(op, id);
    return "submit";
  }

  finishReview(operation: string): void {
    this.#bound.delete(operation);
  }

  // A bound question waits only for its own live row. Ordinary restored
  // messages still wait for their displayed editor and transcript.
  waitForSelection(id: string, operation: string): Promise<void> | undefined {
    const review = this.#bound.get(operation) === id;
    const waiting = () => review
      ? this.#bound.get(operation) === id && !(this.#received && this.#listed.has(id))
      : (this.#opening ?? this.#current) === id && this.#listed.has(id) && this.#ready() !== id;
    if (!waiting()) return;
    return new Promise(resolve => {
      let frame: number;
      const finish = () => {
        cancelAnimationFrame(frame);
        clearTimeout(limit);
        resolve();
      };
      const check = () => {
        if (!waiting()) return finish();
        frame = requestAnimationFrame(check);
      };
      const limit = setTimeout(finish, review ? 8000 : 2000);
      frame = requestAnimationFrame(check);
    });
  }

  steerOnly(id: string, operation: string, text: unknown): boolean {
    if (this.#steer?.id !== id) return false;
    if (this.#steer.text !== undefined && typeof text === "string" && !matchesPrompt(this.#steer.text, text)) return false;
    const dataset = this.#dataset();
    // Never obstruct a previously authored offline message.
    return typeof dataset !== "string" || !authored(dataset, id, operation);
  }

  postedSteer(id: string): void {
    if (this.#steer?.id === id) this.#steer = undefined;
  }

  permits(id: string, operation?: string): boolean {
    if (!this.#received || !this.#listed.has(id)) return false;
    if (operation !== undefined && this.#bound.get(operation) === id) return true;
    if (this.#ready() === id) return true;
    const dataset = this.#dataset();
    return operation !== undefined && typeof dataset === "string" && authored(dataset, id, operation);
  }

  #schedule(): void {
    if (this.#frame === 0) this.#frame = requestAnimationFrame(() => this.#sync());
  }

  #sync(): void {
    this.#frame = 0;
    const id = screen();
    const asked = this.#opening;
    if (asked !== undefined && id !== undefined && id !== asked && this.#picks < 3) {
      // Use the same selection and temporary row as the page's Create flow.
      // The real list replaces it. Never copy editor text between sessions.
      const detail = this.#known(asked) ? { id: asked } :
        { id: asked, session: pending(asked, this.#received) };
      // The page installs its listener after mount. Bound the wait if the
      // requested row cannot be opened, keeping delivery disabled.
      this.#picks++;
      window.dispatchEvent(new CustomEvent("cowboy:pick-session", { detail }));
      this.#schedule();
    }
    if (id !== undefined && id !== this.#current && (asked === undefined || asked === id)) {
      this.#opening = undefined;
      this.#current = id;
      remember(id);
    }
    guardSend(id === undefined || this.#opening !== undefined || !this.#known(id));
  }

  receive(message: Json): Json {
    const type = message["type"];
    const rows = message["sessions"];
    const id = this.#opening ?? this.#current;
    if (type === "sessions" && array(rows)) {
      this.#picks = 0;
      this.#received = message["partial"] !== true;
      // A failed reconnect lists only saved rows. They prove nothing new, and
      // take nothing away: a message for a known session still waits here.
      if (this.#received) {
        this.#listed.clear();
        for (const row of rows) this.#learn(row);
      }
      this.#schedule();
      // A missing link must neither select another conversation nor let
      // the GUI prune the draft while the list catches up.
      if (id !== undefined && !rows.some(row => record(row) && row["id"] === id))
        return { ...message, sessions: [...rows, pending(id, this.#received)] };
    } else if (type === "session_updated" && this.#received) {
      this.#learn(message["session"]);
      this.#schedule();
    } else if (type === "session_removed") {
      this.#listed.delete(String(message["session_id"]));
      if (message["session_id"] === this.#current) this.#current = undefined;
      this.#schedule();
    }
    return message;
  }

  #learn(row: unknown): void {
    if (!record(row) || typeof row["id"] !== "string") return;
    if (writable(row)) this.#listed.add(row["id"]);
    else this.#listed.delete(row["id"]);
  }
}

const writable = (row: Json): boolean =>
  row["trashed_at_ms"] === undefined && typeof row["history_unavailable"] !== "string";

function lastTab(): string | null {
  try { return sessionStorage.getItem(TAB); } catch { return null; }
}

function remember(id: string): void {
  try { sessionStorage.setItem(TAB, id); } catch { /* The in-memory selection still works. */ }
}
