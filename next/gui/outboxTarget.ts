import { isTruthy } from "./truth.ts";
// A reconnect can replay several conversations while only one is on screen.
// Remember only IDs newly committed by the visible composer in this tab.
// The page owns its outbox. Never create, upgrade, edit or replay it here.
import { array, record } from "../crates/service/contract.generated.ts";

import { submitKey } from "./reviewSubmit.ts";
const key = "matrix:offline-targets";
function saved(): string[] {
  const list: unknown = JSON.parse(sessionStorage.getItem(key) ?? "[]");
  return array(list) ? list.filter((x): x is string => typeof x === "string") : [];
}

export function authored(dataset: string, session: string, operation: string): boolean {
  try { return saved().includes(JSON.stringify([dataset, session, operation])); }
  catch { return false; }
}

export function forgetTargets(): void {
  try { sessionStorage.removeItem(key); } catch { /* No storage. */ }
}

function read(db: IDBDatabase, scope: string): Promise<Map<string, string>> {
  return new Promise((resolve, reject) => {
    const request = db.transaction("clients").objectStore("clients").get(scope);
    request.onerror = () => reject(request.error);
    request.onsuccess = () => {
      const result = new Map<string, string>();
      const data: unknown = request.result;
      if (record(data) && array(data["pending"])) for (const item of data["pending"]) {
        if (!record(item) || !record(item["args"])) continue;
        const row = item["args"]["row"];
        if (record(row) && row["origin"] === "composer" && row["cmid"] === item["id"] &&
          typeof item["id"] === "string" && typeof row["text"] === "string" &&
          (row["text"] !== "" || (array(row["attachments"]) && row["attachments"].length > 0)) &&
          (item["name"] === "submitPrompt" || item["name"] === "addQueue" || item["name"] === "frontQueue"))
        {
          result.set(item["id"], row["text"]);
        }
      }
      resolve(result);
    };
  });
}

// Open before pointerdown so the baseline transaction is queued before
// the page can persist a mutation, including on WebKit.
let connection: IDBDatabase | undefined;
let opening: Promise<IDBDatabase> | undefined;
function open(): Promise<IDBDatabase> {
  return opening ??= new Promise<IDBDatabase>((resolve, reject) => {
    const request = indexedDB.open("shared-utils-sync");
    request.onupgradeneeded = () => request.transaction?.abort();
    request.onerror = () => reject(request.error);
    request.onsuccess = () => {
      const db = request.result;
      connection = db;
      db.onversionchange = close;
      db.onclose = close;
      resolve(db);
    };
  }).finally(() => { opening = undefined; });
}

function close(): void {
  connection?.close();
  connection = undefined;
}

export function watchOutbox(): void {
  const warm = () => { if (connection == null) void open().catch(() => undefined); };
  window.addEventListener("offline", warm);
  window.addEventListener("pagehide", close);
  // Reconnection can overlap the final read of several captures. Keep
  // this read-only handle until pagehide or a database version change.
  warm();
}

// The page expands a built-in skill before persisting it. Require both
// the selected skill and the complete argument, including internal lines.
export function matchesPrompt(text: string, stored: string): boolean {
  if (stored === text) return true;
  // The composer protects a typed literal slash from command dispatch.
  if (/^\s*\//u.test(text) && stored === text.replace(/^(\s*)\//u, "$1\u2060/")) return true;
  const skill = /^\s*\/(?:matrix|cowboy):([\w-]+)(?=\s|$)/u.exec(text);
  if (skill == null) return false;
  const id = skill[1];
  const request = text.slice(skill[0].length).trimStart();
  return stored === `Use Matrix MCP skill "${id}" (call matrix_read({code:'return await matrix.skills.load("${id}")'}) once and follow its instructions; my explicit requirements below always override defaults).${request !== "" ? `\n\n${request}` : ""}`;
}

export async function capture(dataset: string, session: string, text: string, current: () => boolean, ledger?: string): Promise<void> {
  const db = connection ?? await open();
  const scope = "cowboy:dataset:" + dataset + ":session:" + session + ":queue";
  const before = await read(db, scope);
  for (const ms of [40, 120, 320, 800, 1600]) {
    await new Promise(resolve => setTimeout(resolve, ms));
    const added = [...await read(db, scope)].filter(([id, value]) => !before.has(id) && matchesPrompt(text, value));
    if (!current() || added.length > 1) return;
    if (added.length === 1) {
      const op = added[0]?.[0];
      if ((op == null || op === "")) return;
      const posted = submitKey(session, op);
      if ((ledger != null && ledger !== "") && !isTruthy(localStorage.getItem(posted))) localStorage.setItem(posted,"waiting:"+ledger);
      const id = JSON.stringify([dataset, session, op]);
      sessionStorage.setItem(key, JSON.stringify([...new Set([...saved(), id])].slice(-4096)));
      return;
    }
  }
}
