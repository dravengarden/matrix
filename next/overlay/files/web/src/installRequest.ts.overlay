import { useCallback, useEffect, useState, useSyncExternalStore } from "react";
import { apiFetchStatus } from "./api/httpClient";
import type { SessionMeta } from "./protocol";
import { notify, useStoreSelector } from "./store";

// An extension an agent asks for. Nothing is installed before a person presses
// Install here. The answer names the exact card it was drawn from (`binding`),
// so a card that changed in between can never be the one that is answered.

export interface InstallRequest {
  session: string;
  operation: string;
  binding: string;
  machine: string;
  title: string;
  reason: string;
  source: "catalog" | "url" | "file";
  address: string;
  kind: "workspace_extension" | "machine_browser";
  plugin: string;
  version: string;
  publisher: string;
  key: string;
  known: boolean;
  digest: string;
  replaces?: string;
  /** Another publisher, whose extension this one takes the place of. */
  replaces_publisher?: string;
  /** What it replaces was not installed in a way that names its publisher here. */
  replaces_unknown?: boolean;
  /** The address that gave the file, if the first one led to another. */
  fetched?: string;
  sessions: number;
  asked_ms: number;
  until_ms: number;
}

/** The question stays. The page comes back to its session after the sign-in. */
const SIGN_IN =
  "Installing needs a sign-in from the last five minutes. Sign in again. You come back to this question and choose Install once more.";
const ADDRESS = "/api/extension-requests";
/** A card can change without a change of the list, such as its sessions. */
const LOOK_AGAIN_MS = 30_000;
const NONE: readonly InstallRequest[] = [];

let cards = NONE;
let wanted = "";
let timer: ReturnType<typeof setInterval> | undefined;
let reading = 0;
const notices = new Map<string, string>();
const listeners = new Set<() => void>();

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return (): void => {
    listeners.delete(listener);
  };
}

function show(next: readonly InstallRequest[]): void {
  if (JSON.stringify(next) !== JSON.stringify(cards)) cards = next;
  for (const listener of listeners) listener();
}

async function read(): Promise<void> {
  const turn = ++reading;
  const response = await apiFetchStatus(ADDRESS, { cache: "no-store" });
  if (!response.ok) throw new Error(`Could not read the requests (${response.status})`);
  const body = (await response.json()) as { cards: InstallRequest[] };
  if (turn === reading && wanted !== "") show(body.cards);
}

function follow(sessions: string): void {
  if (sessions === wanted) return;
  wanted = sessions;
  globalThis.clearInterval(timer);
  timer = undefined;
  if (sessions === "") {
    reading++;
    notices.clear();
    show(NONE);
    return;
  }
  // A failed read is repeated by the timer. It changes nothing.
  const again = (): void => void read().catch(() => undefined);
  timer = globalThis.setInterval(again, LOOK_AGAIN_MS);
  again();
}

function asking(sessions: readonly SessionMeta[]): string {
  return sessions
    .flatMap((row) => (row.attention?.installs ? [`${row.id}:${row.attention.installs}`] : []))
    .sort()
    .join();
}

/** Every open card, whichever session asked. */
export function useInstallRequests(): readonly InstallRequest[] {
  const sessions = useStoreSelector((state) => asking(state.sessions));
  useEffect(() => follow(sessions), [sessions]);
  return useSyncExternalStore(
    subscribe,
    () => cards,
    () => NONE,
  );
}

export function useInstallRequest(sessionId: string): InstallRequest | null {
  return useInstallRequests().find((card) => card.session === sessionId) ?? null;
}

const same = (card: InstallRequest): string => `${card.session}/${card.operation}`;

async function answerCard(card: InstallRequest, install: boolean): Promise<void> {
  const { session, operation, binding } = card;
  const response = await apiFetchStatus(ADDRESS, {
    expectedStatuses: [409, 428],
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ session, operation, binding, install }),
  });
  if (response.status === 428) {
    notices.set(same(card), SIGN_IN);
  } else if (!response.ok) {
    const told = (await response.json().catch(() => null)) as { reason?: string } | null;
    notices.set(same(card), told?.reason ?? "The answer is not confirmed. Look at the card again.");
  } else {
    notices.delete(same(card));
    show(cards.filter((row) => same(row) !== same(card)));
  }
  await read().catch(() => undefined);
  const notice = notices.get(same(card));
  if (notice !== undefined && !cards.some((row) => same(row) === same(card))) {
    notices.delete(same(card));
    notify(notice, "error");
  }
  show([...cards]);
}

/** The state belongs to the question, so it stays if its card is drawn anew. */
export function useInstallAnswer(card: InstallRequest): {
  busy: "install" | "refuse" | null;
  failure: string | null;
  signIn: boolean;
  answer: (install: boolean) => void;
} {
  const [busy, setBusy] = useState<"install" | "refuse" | null>(null);
  const failure = useSyncExternalStore(
    subscribe,
    () => notices.get(same(card)) ?? null,
    () => null,
  );
  const answer = useCallback(
    (install: boolean): void => {
      if (busy) return;
      setBusy(install ? "install" : "refuse");
      answerCard(card, install)
        .catch(() => {
          notices.set(same(card), "The answer is not confirmed. Look at the card again.");
          show([...cards]);
        })
        .finally(() => setBusy(null));
    },
    [busy, card],
  );
  return { busy, failure, signIn: failure === SIGN_IN, answer };
}

export function installTitle(card: InstallRequest): string {
  return `Install ${card.plugin} ${card.version} on ${card.machine}?`;
}

const SOURCE = { catalog: "Catalog", url: "Address", file: "File of the session" };

export interface InstallFact {
  label: string;
  text: string;
  warn?: boolean;
}

function replaced(card: InstallRequest): { text: string; warn: boolean } {
  const { replaces, replaces_publisher: other } = card;
  if (replaces === undefined) return { text: "Nothing", warn: false };
  if (other !== undefined) {
    return {
      text: `${replaces} of ${other}. The publisher changes from ${other} to ${card.publisher}.`,
      warn: true,
    };
  }
  return card.replaces_unknown
    ? { text: `${replaces}. Its publisher is not known here and may be another one.`, warn: true }
    : { text: `${replaces} of the same publisher`, warn: false };
}

/** What the person decides on, in the order of its weight. */
export function installFacts(card: InstallRequest): InstallFact[] {
  const does =
    card.kind === "machine_browser"
      ? "Adds Chromium and runs it as the user of the Machine service."
      : "Adds views. Reads GitHub through the gh sign-in of the Machine's user. Adds no program.";
  return [
    {
      label: "Publisher",
      text: card.known
        ? `${card.publisher} (known)`
        : `${card.publisher}: unknown publisher. This name is not checked. Installing trusts its key ${card.key} from now on.`,
      warn: !card.known,
    },
    { label: "Machine", text: card.machine },
    { label: "It can", text: does },
    { label: "Replaces", ...replaced(card) },
    {
      label: "Active sessions",
      text: card.sessions === 0 ? "None use it" : `${card.sessions} use the one it replaces`,
    },
    { label: SOURCE[card.source], text: card.address },
    ...(card.fetched === undefined ? [] : [{ label: "Fetched from", text: card.fetched }]),
    { label: "Digest", text: card.digest },
    { label: "Asked by", text: card.title },
  ];
}
