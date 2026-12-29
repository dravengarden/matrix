// Bridge the old page's draft APIs only for the standalone adapter. The
// adapter supplies proof of a local refusal, never a timeout or a lost POST.
import { imageTokensInText } from "./src/attachments";
import { type StoredDraft } from "./src/draftRestore";
import {
  announceDraft, appendComposerDraft, appendDraftTextDurable, composerDraftIsEmpty,
  draftsDurable, getDraft,
} from "./src/draftStore";
import { productSyncDatabase } from "./src/productSyncDatabase";
import { discardMessage } from "./src/store/queueRecovery";
import { outgoingText } from "./src/store/queueActions";
import { notify, qClients, qFailure, qStatus, queuePreviews, rt, subscribe } from "./src/store/state";
import type { QueuedMessage } from "./src/store/types";

// Capture before the composer clears. The outbox has already trimmed
// trailing whitespace and may have expanded a skill. Bind the original
// to that mutation only, and forget it as soon as the mutation leaves.
const originals = new Map<string, string>();
function rememberDrafts() {
  for (const id of originals.keys()) if (!qStatus.has(id)) originals.delete(id);
  for (const [session, previews] of queuePreviews) {
    for (const [id, { row }] of previews) {
      if (!row || row.origin !== "composer" || row.cmid !== id || originals.has(id)) continue;
      const draft = getDraft(session);
      if (draft.text && outgoingText(draft.text) === row.text &&
        row.attachments.length === draft.attachments.length &&
        row.attachments.every((file, i) => file.id === draft.attachments[i]?.id))
        originals.set(id, draft.text);
    }
  }
}

const tick = () => new Promise<void>((resolve) => setTimeout(resolve, 25));

async function saved(session: string, row: QueuedMessage): Promise<boolean> {
  for (let i = 0; !draftsDurable() && i < 80; i++) await tick();
  const raw = localStorage.getItem("matrix:composer-draft:" + session);
  if (!raw) return false;
  const mirror = JSON.parse(raw);
  if (mirror.text !== row.text) return false;
  if (!row.attachments.length) return true;
  const files = mirror.attachmentsInDatabase
    ? (await productSyncDatabase.cache<StoredDraft>({ kind: "session", session, state: "draft" }).load())?.attachments
    : mirror.attachments;
  return JSON.stringify(files) === JSON.stringify(row.attachments);
}

async function recover(session: string, id: string, reason: string, valid: () => boolean) {
  // The original page clears its source after local persistence and paint.
  // An edit during either await always wins, including a whitespace-only edit.
  const client = qClients.get(session);
  if (!client) return;
  const failed = () => valid() && qClients.get(session) === client &&
    qStatus.get(id) === "failed" && qFailure.get(id) === reason;
  for (let i = 0; i < 40; i++) {
    await tick();
    if (!failed()) continue;
    const pending = client.pending().find((item) => item.id === id);
    if (!pending || !["submitPrompt", "addQueue", "frontQueue", "forceQueue"].includes(pending.name)) return;
    const sent = (pending.args as { row?: QueuedMessage }).row;
    if (!sent || sent.cmid !== id || sent.origin !== "composer" || sent.currentTurn) return;
    const row = { ...sent, text: originals.get(id) ?? sent.text };
    const draft = getDraft(session);
    if (draft.text || !composerDraftIsEmpty(session)) {
      if (draft.text !== row.text) return;
      continue;
    }
    if (row.attachments.length) appendComposerDraft(session, { text: "", attachments: row.attachments });
    if (appendDraftTextDurable(session, row.text) !== "ok") return;
    if (await saved(session, row) && failed()) await discardMessage(session, id);
    return;
  }
}

// The desktop Notice has a fixed title for an ordinary rejected row.
// When a newer draft or a storage failure prevents transfer, retain every
// original control and correct just that operation's heading.
function labelRefusal(id: string, reason: string, valid: () => boolean) {
  const key = CSS.escape(id);
  const row = `[data-cockpit-held-row="${key}"],[data-desktop-item="opt-${key}"]`;
  const title = '[data-ui-notice] > :nth-child(2) > span:first-child';
  const observe = new MutationObserver(update);
  function update() {
    const proved = qStatus.get(id) === "failed" && qFailure.get(id) === reason && valid();
    for (const box of document.querySelectorAll(row)) {
      const heading = box.querySelector(title);
      if (proved && heading?.textContent === "HOLD UNCONFIRMED") heading.textContent = "NOT DELIVERED";
      if (!proved && heading?.textContent === "NOT DELIVERED") heading.textContent = "HOLD UNCONFIRMED";
    }
    if (!proved) observe.disconnect();
  }
  observe.observe(document.body, { childList: true, subtree: true });
  update();
}

export function connect(screen: () => string | undefined) {
  // Subscribe only after the page has opened its own connection.
  const listen = () => {
    if (!rt.socket) return;
    subscribe(rememberDrafts);
    document.removeEventListener("pointerdown", listen, true);
    document.removeEventListener("keydown", listen, true);
  };
  document.addEventListener("pointerdown", listen, true);
  document.addEventListener("keydown", listen, true);
  window.addEventListener("cowboy:product-sign-out", () => originals.clear());
  document.addEventListener("click", (event) => {
    if (!(event.target instanceof Element)) return;
    const button = event.target.closest('button[aria-label^="remove "]');
    const session = button && screen();
    if (!session) return;
    const before = getDraft(session);
    setTimeout(() => {
      if (screen() !== session) return;
      const after = getDraft(session);
      const ids = new Set(after.attachments.map((file) => file.id));
      const removed = before.attachments.filter((file) => !ids.has(file.id));
      if (removed.length !== 1 || before.text !== after.text) return;
      const missing = imageTokensInText(after.text).filter((token) => !ids.has(token.id));
      if (!missing.length || missing.some((token) => token.id !== removed[0]?.id)) return;
      // The compact phone textarea has no deleteImage implementation.
      const input = document.querySelector<HTMLTextAreaElement>("[data-mobile-primary-composer] textarea[data-mobile-native-textarea]");
      if (input && input.value === after.text) {
        for (const token of missing.reverse()) input.setRangeText("", token.from, token.to, "preserve");
        input.dispatchEvent(new Event("input", { bubbles: true }));
      } else announceDraft(session);
    }, 0);
  }, true);
  return (session: string, id: string, reason: string, valid: () => boolean) => {
    labelRefusal(id, reason, valid);
    void recover(session, id, reason, valid).catch(() => {
      // Storage failure leaves the original refused row in the outbox.
    });
    notify(reason, "error", session);
  };
}
