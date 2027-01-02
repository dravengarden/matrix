// The highest number of a change that any answer told this page. A host that is
// not that far yet waits, so no later answer shows an older state.
let highest = 0;

export function saw(number: number | string | null | undefined): void {
  const value = Number(number ?? NaN);
  if (Number.isSafeInteger(value) && value > highest) highest = value;
}

type Net = (input: RequestInfo | URL, init?: RequestInit) => Promise<Response>;

/** The network, where each request to the service names that number. */
export function seeing(network: Net): Net {
  return async (input, init) => {
    if (typeof input !== "string" || !input.startsWith("/v1/")) return network(input, init);
    const headers = new Headers(init?.headers);
    if (highest > 0) headers.set("matrix-seen", String(highest));
    const reply = await network(input, highest > 0 ? { ...init, headers } : init);
    saw(reply.headers.get("matrix-seen"));
    return reply;
  };
}
