// Routes of the page with a module of their own. A module answers only its
// exact paths and leaves every other request to the older ones.
import { fleet } from "./machines.ts";
import { upkeep } from "./maintenance.ts";
import type { PageContext } from "./pageContext.ts";
import { supervisor } from "./supervisor.ts";
import { watches } from "./watches.ts";

export interface Asked {
  readonly req: Request;
  readonly url: URL;
  readonly app: PageContext;
  /** Resolves with the first live list, or when the request ends. */
  readonly ready: () => Promise<void>;
}
/** Without an answer the older routes have the request. */
export type Route = (asked: Asked) => Promise<Response | undefined> | undefined;

const ROUTES: readonly Route[] = [fleet, supervisor, upkeep, watches];

export function more(asked: Asked): Promise<Response | undefined> | undefined {
  if (asked.app.migrating) return undefined;
  for (const route of ROUTES) {
    const answer = route(asked);
    if (answer !== undefined) return answer;
  }
  return undefined;
}
