import { array, record } from "../crates/service/contract.generated.ts";
import type { Json } from "./wire.ts";

const key = "matrix:system-notifications";
function preferences(): Json | undefined {
  try {
    const value: unknown = JSON.parse(localStorage.getItem(key) ??
      localStorage.getItem("cowboy:system-notifications") ?? "{}");
    if (record(value)) return value;
  } catch {
    // Leave unreadable preferences untouched.
  }
  return undefined;
}

function ids(value: Json): Set<string> {
  const list = value["mutedSessionIds"];
  return new Set(array(list) ? list.filter((id): id is string => typeof id === "string") : []);
}

/** The old menu writes a device preference even when push is off. Only a
 * local menu gesture can promote that choice to a service command. */
export function watchMute(apply: (id: string, muted: boolean) => void): void {
  document.addEventListener("click", (event) => {
    if (!(event.target instanceof Element)) return;
    const item = event.target.closest('[role="menuitem"]');
    if (item == null || !/^(Unmute|Mute) notifications/.test(item.textContent.trim())) return;
    const before = preferences();
    if (before == null) return;
    const previous = ids(before);
    setTimeout(() => {
      const after = preferences();
      if (after == null) return;
      const next = ids(after);
      const changes = [...previous.symmetricDifference(next)];
      const id = changes[0];
      if (changes.length === 1 && id?.startsWith("n-") === true) apply(id, next.has(id));
    }, 0);
  }, true);
}

/** Mirror only confirmed rows. Preserve unrelated notification settings and
 * sessions absent from this update. A storage event refreshes this tab too. */
export function showMute(message: Json): void {
  const rows = message["type"] === "session_updated" ? [message["session"]] :
    message["type"] === "sessions" && array(message["sessions"]) ? message["sessions"] : [];
  if (rows.length === 0) return;
  const current = preferences();
  if (current == null) return;
  const muted = ids(current);
  let changed = false;
  for (const row of rows) {
    if (!record(row) || typeof row["id"] !== "string" || !row["id"].startsWith("n-")) continue;
    const id = row["id"];
    const value = row["next_muted"] === true;
    if (muted.has(id) === value) continue;
    if (value) muted.add(id);
    else muted.delete(id);
    changed = true;
  }
  if (!changed) return;
  try {
    localStorage.setItem(key, JSON.stringify({ ...current, mutedSessionIds: [...muted] }));
    globalThis.dispatchEvent(new StorageEvent("storage", { key, storageArea: localStorage }));
  } catch {
    // Storage may be unavailable. The service still owns the mute.
  }
}
