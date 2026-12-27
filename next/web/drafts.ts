// Tab storage survives the round trip through the issuer. A second tab
// editing the same session must not overwrite this tab's unfinished text.
import { el } from "./dom.ts";

const name = el<HTMLInputElement>("name");
const first = el<HTMLTextAreaElement>("first");
const source = el<HTMLSelectElement>("source");
const text = el<HTMLTextAreaElement>("text");
let scope = "";
let current = "";
const memory = new Map<string, string>();

function read(key: string): string | null {
  const id = JSON.stringify(["matrix.draft", scope, key]);
  try {
    return memory.get(id) ?? sessionStorage.getItem(id);
  } catch {
    return memory.get(id) ?? null;
  }
}

function save(key: string, value: string) {
  const id = JSON.stringify(["matrix.draft", scope, key]);
  memory.set(id, value);
  try {
    if (value === "") sessionStorage.removeItem(id);
    else sessionStorage.setItem(id, value);
  } catch {
    el("storageWarning").hidden = false;
  }
}

export function openDrafts(person: string): string | null {
  scope = person;
  name.value = read("name") ?? name.value;
  first.value = read("first") ?? "";
  source.value = read("provider") ?? source.value;
  return read("selection")?.slice(1) ?? null;
}

export function selectDraft(session: string): string {
  current = session;
  save("selection", "/" + session);
  text.value = read("prompt:" + session) ?? "";
  return read("notice:" + session) ?? "";
}

export function notSent(session: string): void {
  save("notice:" + session, "Not sent. Sign-in ended. Review before sending.");
}

export function clearDraft(session: string, original?: string): void {
  save("notice:" + session, "");
  if (session === "") {
    for (const key of ["name", "first", "provider"]) save(key, "");
    first.value = "";
    name.value = "n-" + crypto.randomUUID();
  } else if (read("prompt:" + session) === original) {
    save("prompt:" + session, "");
    if (current === session && text.value === original) text.value = "";
  }
}

el("create").addEventListener("input", () => {
  save("name", name.value);
  save("first", first.value);
  save("provider", source.value);
});
text.addEventListener("input", () => save("prompt:" + current, text.value));
