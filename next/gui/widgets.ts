import type { Call } from "./service.ts";

// A confirmation follows the original page's preview. Never retry it here.
export const widgetPath: RegExp = /^\/api\/sessions\/(n-[\w.:-]+)\/widgets\/([\w-]+)\/interactions$/;
export function widgetRequest(req: Request, path: string, call: Call): Promise<Response> | undefined {
  const widget = widgetPath.exec(path);
  if (widget != null && req.method === "POST")
    return req.text().then(body => call(`/v1/widgets/${widget[1]}/${widget[2]}/interactions`, {
      method: "POST", headers: { "content-type": "application/json" }, body, signal: req.signal,
    }));
  return undefined;
}

export const artifactPath: RegExp = /^\/api\/artifacts\/([0-9a-f]{64}\.(?:png|jpg|webp|gif))$/;
