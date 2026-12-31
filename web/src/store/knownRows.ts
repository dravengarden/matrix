import { accountIdentity, type AccountIdentity, sessionAccountIdentity } from "../accountIdentity";
import { knownAccountKey, type KnownProvider, type KnownRows, lastKnownRows } from "../lastKnownRows";
import { productSyncPrincipal } from "../productSyncIdentity";
import type { SessionMeta } from "../protocol";
import { peekProviderCatalog, providerPresentationEntry } from "../providerCatalogRegistry";
import { peekSubscriptionAccounts } from "../subscriptionAccounts";
import { rt } from "./state";

/** The facts of exactly these rows: confirmed ones, else the stored ones. */
export function knownRows(sessions: readonly SessionMeta[]): KnownRows | undefined {
  const user = productSyncPrincipal();
  if (user === undefined) return undefined;
  const before = lastKnownRows();
  const inventory = peekSubscriptionAccounts();
  const catalog = peekProviderCatalog();
  const models: Record<string, string> = {};
  const accounts: Record<string, AccountIdentity> = {};
  const providers: Record<string, KnownProvider> = {};
  for (const session of sessions) {
    const { id, provider } = session;
    const model = rt.state.configOptions.get(id)?.find((option) => option.id === "model")?.currentValue ??
      before?.models[id];
    if (typeof model === "string") models[id] = model;

    const key = knownAccountKey(provider, session.provider_account_id ?? "default");
    accounts[key] ??= inventory !== undefined && session.owner_user_id === inventory.dataset.user_id
      ? accountIdentity(inventory, provider, session.provider_account_id ?? "default")
      : sessionAccountIdentity(undefined, session);
    // Nobody has said anything about it yet.
    if (accounts[key].pending || (inventory === undefined && before?.accounts[key] === undefined)) delete accounts[key];

    if (providers[provider] !== undefined) continue;
    const entry = catalog && providerPresentationEntry(
      catalog.providers, provider, session.provider_version, session.provider_generation_digest,
    );
    if (!entry) {
      const stored = before?.providers[provider];
      if (stored) providers[provider] = stored;
      continue;
    }
    const { display, ui } = entry.manifest;
    const icon = ui.assets.find((asset) => asset.id === display.icon_asset);
    providers[provider] = {
      name: display.name,
      ...(icon ? { icon: { media_type: icon.media_type, accessible_label: icon.accessible_label, content: icon.content } } : {}),
    };
  }
  return { user, models, accounts, providers };
}
