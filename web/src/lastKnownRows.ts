// What a session row shows beside its stored title: model, account label and
// Provider mark. The session list paints from this device before the Service
// answers, and these facts arrive later than the list. The last confirmed ones
// are therefore stored in the same record as the list and leave the device
// with it. They are for drawing only: no decision and no request reads them.
import type { ProviderCatalogEntry } from "@cowboy/provider-ui";
import type { AccountIdentity } from "./accountIdentity";
import { productSessionSignal } from "./productSessionEnd.ts";
import { productSyncPrincipal } from "./productSyncIdentity.ts";

type Asset = ProviderCatalogEntry["manifest"]["ui"]["assets"][number];
export interface KnownProvider {
  readonly name: string;
  readonly icon?: Pick<Asset, "media_type" | "accessible_label" | "content">;
}
export interface KnownRows {
  readonly user: string;
  /** Model option by session. */
  readonly models: Readonly<Record<string, string>>;
  /** By `knownAccountKey`. */
  readonly accounts: Readonly<Record<string, AccountIdentity>>;
  readonly providers: Readonly<Record<string, KnownProvider>>;
}

export const knownAccountKey = (provider: string, account: string): string => `${provider}\n${account}`;

function record(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}
const texts = (value: Record<string, unknown>, keys: readonly string[]): boolean =>
  keys.every((key) => typeof value[key] === "string");
function entries<T>(value: unknown, valid: (item: unknown) => boolean): Record<string, T> {
  return record(value)
    ? Object.fromEntries(Object.entries(value).filter((row): row is [string, T] => valid(row[1])))
    : {};
}
function validIcon(value: unknown): boolean {
  if (!record(value) || !texts(value, ["media_type", "accessible_label"]) || !record(value.content)) return false;
  const { content } = value;
  return content.kind === "vector_path"
    ? texts(content, ["path", "view_box"]) &&
      (content.gradient == null || (record(content.gradient) && Array.isArray(content.gradient.stops) &&
        content.gradient.stops.every(record)))
    : texts(content, ["base64"]);
}

/** A damaged fact is dropped alone; the row then waits for the Service. */
export function decodeKnownRows(value: unknown): KnownRows | undefined {
  if (!record(value) || typeof value.user !== "string") return undefined;
  return {
    user: value.user,
    models: entries<string>(value.models, (item) => typeof item === "string"),
    accounts: entries<AccountIdentity>(value.accounts, (item) =>
      record(item) && texts(item, ["id", "label", "short", "description"]) &&
      typeof item.named === "boolean" && typeof item.available === "boolean"),
    providers: entries<KnownProvider>(value.providers, (item) =>
      record(item) && typeof item.name === "string" && (item.icon === undefined || validIcon(item.icon))),
  };
}

let known: KnownRows | undefined;
const readers = new Set<() => void>();
const writers = new Set<() => void>();

/** The stored facts, only for the person they were stored for. */
export function lastKnownRows(): KnownRows | undefined {
  return known !== undefined && !productSessionSignal().aborted && known.user === productSyncPrincipal()
    ? known
    : undefined;
}
export function restoreKnownRows(rows: KnownRows | undefined): void {
  known = rows;
  for (const reader of readers) reader();
}
export function subscribeKnownRows(reader: () => void): () => void {
  readers.add(reader);
  return () => {
    readers.delete(reader);
  };
}

/** A fact of some row was confirmed. Its owner calls this; the replica stores. */
export function knownRowsChanged(): void {
  for (const writer of writers) writer();
}
export function onKnownRowsChanged(writer: () => void): () => void {
  writers.add(writer);
  return () => {
    writers.delete(writer);
  };
}
