/** What a session of this service has none of. The page reads each of these
 * for the section it then holds; an error there would say something broke. */
export function noneYet(method: string, path: string): Response | undefined {
  // The old task client treats 404 as a device-local acknowledgement.
  if (method === "POST" && /^\/api\/sessions\/n-[^/]+\/tasks\/acknowledge$/.test(path))
    return new Response(null, { status: 404 });
  if (method === "GET") {
    const asked = /^\/api\/sessions\/n-[^/]+\/(watches|supervisor|cache-metrics)$/.exec(path)?.[1];
    // The page would ask for the watches of every busy session again and again.
    // What it knows of them comes with the rows of the list.
    if (asked === "watches") return Response.json({ watches: [] });
    if (asked !== undefined) return Response.json(null);
  }
  if (method !== "GET" || !/^\/api\/sessions\/n-[^/]+\/context$/.test(path)) return undefined;
  return Response.json({
    revision: 0,
    applied_revision: 0,
    sources: [],
    next_agent: null,
    source_sessions: [],
    delivery: null,
    max_sources: 32,
  });
}

/** The browsers of a service that offers none. With `null` the page shows none
 * of them, as after an error, but reports no fault of the line. */
export const noBrowsers = (method: string, path: string): Response | undefined =>
  method === "GET" && (path === "/api/browsers" || path === "/api/browser-index") ? Response.json(null) : undefined;

/** The same for reports that name no session. */
export class Nowhere {
  #told = false;
  answer(method: string, path: string): Response | undefined {
    // Nobody collects these here, the service has timings of its own. The page
    // counts each refused report as lost evidence. Once says it for all of them.
    if (method !== "POST" || !/^\/api\/telemetry\/v1\/(logs|metrics|traces)$/.test(path)) return undefined;
    if (!this.#told) {
      this.#told = true;
      return undefined;
    }
    return new Response(null, { headers: { "content-type": "application/x-protobuf" } });
  }
}
