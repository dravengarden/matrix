// Only the place of a change survives a full-page sign-in. The person makes the
// change again there.
const KEY = "matrix:fresh-sign-in";
/** The service forgets a started sign-in earlier. */
const LIFE_MS = 600_000;
const PLACES = ["agents", "defaults", "extensions", "skills", "tools", "translation"] as const;

export interface Place {
  place: (typeof PLACES)[number];
  /** The session or the Machine of the change. */
  of?: string;
}

export function rememberPlace({ place, of }: Place, storage: Pick<Storage, "setItem">, now: number): void {
  storage.setItem(KEY, JSON.stringify([now, place, of ?? ""]));
}

/** Gives it once. */
export function takePlace(storage: Pick<Storage, "getItem" | "removeItem">, now: number): Place | undefined {
  const saved = storage.getItem(KEY);
  storage.removeItem(KEY);
  if (saved === null) return undefined;
  const [at, name, of]: unknown[] = JSON.parse(saved) as unknown[];
  const place = PLACES.find((known) => known === name);
  if (typeof at !== "number" || now < at || now - at > LIFE_MS || !place || typeof of !== "string") return undefined;
  return /^[\w.:-]{1,128}$/.test(of) ? { place, of } : { place };
}
