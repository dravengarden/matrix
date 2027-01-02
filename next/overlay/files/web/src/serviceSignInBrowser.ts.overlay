/** Resolve only the optional Machine route. An active challenge always
 * offers the device action independently of the Machine inventory. */
import { legacyCardBrowsers, retiredDefaultProvider, type SubscriptionSnapshot } from "./subscriptionAccounts";

export type ServiceSignInBrowser =
  | { kind: "unknown" }
  /** No Machine browser serves this Provider's card on this Service. */
  | { kind: "device" }
  | { kind: "machine"; owner: string; dataset: string; account: string }
  /** A retired card without an available Machine browser. */
  | { kind: "refused" };

// Older snapshots may omit the retirement and family tables.
const RETIRED_CARD_PROVIDERS = ["claude-code", "codex", "grok", "claude-deepseek", "codex-deepseek", "deepseek-harness"];

export function serviceSignInBrowser(
  snapshot: SubscriptionSnapshot | undefined,
  owner: string | undefined,
  provider: string,
): ServiceSignInBrowser {
  if (!snapshot || !owner) return { kind: "unknown" };
  const card = snapshot.machine_browser === "enabled"
    ? legacyCardBrowsers(snapshot).find((browser) => browser.available && browser.providers.includes(provider))
    : undefined;
  if (card) {
    return { kind: "machine", owner, dataset: snapshot.dataset.dataset_id, account: card.account_id };
  }
  return retiredDefaultProvider(snapshot, provider) || RETIRED_CARD_PROVIDERS.includes(provider)
    ? { kind: "refused" }
    : { kind: "device" };
}
