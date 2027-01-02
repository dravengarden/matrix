// The highest number of a change that any answer told this page. A host that is
// not that far yet waits, so no later answer shows an older state.
let highest = 0;

export function saw(number: number | string | null | undefined): void {
  const value = Number(number ?? NaN);
  if (Number.isSafeInteger(value) && value > highest) highest = value;
}

/** The same request with that number. */
export function withSeen(init: RequestInit | undefined): RequestInit | undefined {
  if (highest === 0) return init;
  const headers = new Headers(init?.headers);
  headers.set("matrix-seen", String(highest));
  return { ...init, headers };
}
