/** What a session of this service has none of. The page reads each of these
 * for the section it then holds; an error there would say something broke. */
export function noneYet(method: string, path: string): Response | undefined {
  // The old task client treats 404 as a device-local acknowledgement.
  if (method === "POST" && /^\/api\/sessions\/n-[^/]+\/tasks\/acknowledge$/.test(path))
    return new Response(null, { status: 404 });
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
