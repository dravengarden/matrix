import type {
  T_QueueAction,
  T_RecordPage,
} from "../crates/service/contract.generated.ts";
import { command } from "./api.ts";

// A history page may end before the queue starts. Never offer to discard
// prompts whose text was missing from the review.
export async function waitingTexts(
  first: T_RecordPage,
  read: typeof command = command,
): Promise<string[]> {
  const ids = first.stopped_queue?.prompts ?? [];
  const texts = new Map<string, string>();
  let page = first;
  for (;;) {
    for (const item of page.items)
      if (item.state.tag === "waiting") texts.set(item.prompt, item.text);
    if (ids.every((id) => texts.has(id)))
      return ids.map((id) => texts.get(id) ?? "");
    const after = page.next;
    if (after === undefined) break;
    const next = await read({
      tag: "history",
      session: first.summary.session,
      after,
    });
    if (
      next.tag !== "record" ||
      next.summary.session !== first.summary.session ||
      (next.next !== undefined && next.next.position <= after.position) ||
      JSON.stringify(next.stopped_queue?.prompts) !== JSON.stringify(ids)
    )
      break;
    page = next;
  }
  throw new Error("Queue changed");
}

export function askQueue(texts: string[]): Promise<T_QueueAction | undefined> {
  const dialog = document.createElement("dialog");
  dialog.className = "queue-choice";
  dialog.setAttribute("aria-labelledby", "queue-title");
  const title = document.createElement("h2");
  title.id = "queue-title";
  title.textContent = "Prompts waiting after Stop";
  const list = document.createElement("ol");
  for (const text of texts) {
    const row = document.createElement("li");
    row.textContent = text;
    list.append(row);
  }
  const note = document.createElement("p");
  note.textContent =
    "Send these before your new prompt, or drop them and send only the new one. Dropped prompts stay in history.";
  dialog.append(title, list, note);
  for (const [label, choice] of [
    ["Cancel", ""],
    ["Send all in order", "send_all"],
    ["Drop older prompts", "drop"],
  ] as const) {
    const b = document.createElement("button");
    b.className = "option";
    b.textContent = label;
    b.onclick = () => dialog.close(choice);
    dialog.append(b);
  }
  document.body.append(dialog);
  return new Promise((resolve) => {
    dialog.onclose = () => {
      dialog.remove();
      const value = dialog.returnValue;
      resolve(value === "send_all" || value === "drop" ? value : undefined);
    };
    dialog.showModal();
  });
}
