import { askQueue, waitingTexts } from "./after-stop.ts";

import { title, rememberTitle, nextTitle } from "./titles.ts";
import { el, line, button } from "./dom.ts";
import { clearDraft, notSent, openDrafts, selectDraft } from "./drafts.ts";
import { command, refreshAccount, showSessions, signedOut, owner, Expired } from "./access.ts";
import type { History as T_RecordPage, WorkerView } from "./worker.ts";
import {
  type Write,
  sameAction,
  type Change,
  writeRequest,
  remember,
  forget,
  restore,
  description,
  progressLabel,
  confirmed,
} from "./pending.ts";
import type {
  T_Entry,
  T_Approval,
  T_Summary,
} from "../crates/service/contract.generated.ts";

import {
  promptState,
  promptLabels,
  startLabels,
  approval,
  Refused,
  InProgress,
} from "./api.ts";
function show(id: string, message: string) {
  const node = el(id);
  node.hidden = message === "";
  node.textContent = message;
}
const name = el<HTMLInputElement>("name"),
  source = el<HTMLSelectElement>("source");
name.value = "n-" + crypto.randomUUID();
name.oninvalid = () => show("notice", "The session ID must begin with n- and contain only letters, numbers, dots, underscores, colons or hyphens.");
const first = el<HTMLTextAreaElement>("first"),
  text = el<HTMLTextAreaElement>("text");
const scroll = el("scroll"),
  thread = el("thread");
const phone = matchMedia(
  "(max-width: 720px), (pointer: coarse) and (max-width: 1024px)",
);
let previous: string | null = null;
const pending = new Map<string, Write>();
const submitting = new WeakSet<Write>();
function visible(q: Write): boolean {
  return q.tag === "create" || sessions.some((s) => s.session === q.session);
}
function unresolved(session: string) {
  return [...pending.values()].filter((q) => q.session === session);
}
function loadPending() {
  try {
    const saved = restore(localStorage, owner());
    pending.clear();
    for (const q of saved) pending.set(q.operation, q);
  } catch {
    show(
      "notice",
      "Local storage is unavailable. Changes cannot be saved safely.",
    );
  }
}
function remove(q: Write) {
  try {
    forget(localStorage, owner(), q);
    pending.delete(q.operation);
  } catch {
    show(
      "notice",
      "Could not clear the saved operation. Check history before trying again.",
    );
  }
}
let listedOnce = false;
window.addEventListener("storage", () => {
  if (!listedOnce) return;
  loadPending();
  render();
});
let selected = "";
let tab = "history";
let sessions: readonly T_Summary[] = [];
let page: T_RecordPage | undefined;
let initialized = false,
  fresh = false;
const active = new Set<string>();
const messages = new Map<string, string>();
function busy() {
  return active.has(selected);
}
let revision = 0;
let timer = 0;
let disconnected = !navigator.onLine;
let rendered = "",
  listed = "";
let latest = true;
function drawer(open: boolean) {
  document.body.classList.toggle("open", open);
  el("rail").inert = phone.matches && !open;
  el("toggle").setAttribute("aria-expanded", String(open));
  if (phone.matches) {
    el("room").inert = open;
    el("welcome").inert = open;
    if (open) el("close").focus();
  } else {
    el("room").inert = false;
    el("welcome").inert = false;
  }
}
phone.onchange = () => drawer(!phone.matches);
el("toggle").onclick = () => drawer(!document.body.classList.contains("open"));
el("shade").onclick = el("close").onclick = () => drawer(false);
document.addEventListener("keydown", (e) => {
  if (
    e.key === "Escape" &&
    phone.matches &&
    !el<HTMLDialogElement>("login").open
  ) {
    drawer(false);
    el("toggle").focus();
  }
});
function run(task: Promise<void>) {
  task.catch(() =>
    show(
      "notice",
      "The page could not finish this action. Check history before continuing.",
    ),
  );
}
function choose(id: string) {
  selected = id;
  initialized = true;
  tab = "history";
  revision++;
  fresh = false;
  page = undefined;
  rendered = "";
  latest = true;
  thread.replaceChildren();
  el("latest").hidden = true;
  const note = selectDraft(id);
  show("notice", messages.get(id) ?? note);
  el("room").hidden = id === "";
  el("welcome").hidden = id !== "";
  if (phone.matches) drawer(false);
  render();
  if (id === "") name.focus();
  else if (!phone.matches) text.focus();
  run(refresh());
}
el("new").onclick = () => choose("");

function list() {
  const affected = new Set(
    [...pending.values()].filter(visible).map((q) => q.session),
  );
  const missing = [...affected].filter(
    (id) => !sessions.some((x) => x.session === id),
  );
  const key = JSON.stringify([sessions, sessions.map((s) => title(s.session)), selected, [...affected]]);
  if (listed === key) return;
  listed = key;
  el("total").textContent = String(sessions.length);
  const nodes = sessions.map((s) => {
    const b = button("", () => choose(s.session));
    b.append(
      line("strong", title(s.session)),
      line("small", title(s.session) === s.session ? "" : s.session),
      line(
        "span",
        affected.has(s.session)
          ? "Check delivery"
          : s.start.tag === "ready"
            ? s.provider
            : startLabels[s.start.tag],
      ),
    );
    if (s.session === selected) b.setAttribute("aria-current", "page");
    return b;
  });
  for (const id of missing)
    nodes.push(button(id + " · Check delivery", () => choose(id)));
  el("list").replaceChildren(...nodes);
  if (nodes.length === 0) el("list").append(line("p", "No sessions yet."));
}

function lookup(id: string) {
  return button("Check status", () => run(inspect(selected, id)), "lookup");
}
function question(why: T_Approval) {
  const box = line("div", "", "approval");
  box.append(
    line("strong", "Approval needed"),
    line("p", why.question, "body"),
  );
  for (const option of why.options) {
    box.append(
      button(option, () => run(change(approval(why, option))), "option"),
    );
  }
  return box;
}
function workerControls(row: HTMLElement, worker: WorkerView) {
  const { attempt_id, state, reason } = worker;
  const label = {
    available: "Worker active",
    ending: "Ending worker",
    ended: "Worker ended",
    unknown: "Worker exit unconfirmed",
  }[state];
  if (state !== "available" || reason !== undefined)
    row.append(
      line("span", reason !== undefined ? label + " · " + reason : label),
    );
  if (state === "available" || state === "unknown" || state === "ending") {
    const end = button(
      "End",
      () => {
        if (page?.worker?.attempt_id === attempt_id)
          run(change({ tag: "end_worker", attempt_id }));
      },
      "stop end",
    );
    end.title = "End this worker and keep the conversation";
    row.append(end);
  }
}
function entry(item: T_Entry): HTMLElement {
  const article = document.createElement("article");
  const row = line("div", "", "row");
  article.setAttribute("aria-label", "Prompt " + item.prompt);
  row.append(line("strong", "Prompt"));
  article.append(row, line("p", item.text, "body"));
  const state = item.state;
  const progress = promptState(item);
  const label = typeof progress === "string" ? promptLabels[progress] : "Held";
  switch (state.tag) {
    case "unknown":
      article.append(
        line("p", label + " · " + state.attempt_id, "reason"),
        lookup(state.attempt_id),
      );
      break;
    case "sending":
      row.append(line("span", label));
      break;
    case "running":
      row.append(
        line("span", label),
        button(
          "Stop",
          () => run(change({ tag: "stop", prompt: item.prompt })),
          "stop",
        ),
      );
      if (page?.worker !== undefined) workerControls(row, page.worker);
      if (state.approval !== undefined)
        article.append(question(state.approval));
      break;
    case "delivered":
      if (state.reference !== undefined)
        article.append(
          line(
            "p",
            "Reply extract · Full text reference " + state.reference,
            "reason",
          ),
        );
      if (state.reply === "") {
        row.append(line("span", label));
        break;
      }
      row.append(line("span", label, "success"));
      article.append(
        line("strong", "Reply", "reply"),
        line("p", state.reply, "body"),
      );
      break;
    case "ended":
    case "held":
    case "kept":
      row.append(line("span", label));
      article.append(line("p", state.reason, "reason"));
      break;
    case "waiting": {
      const why = state.reason;
      if (why.tag !== "unknown" && why.tag !== "unavailable") {
        const stop = button(
          "Stop",
          () => run(change({ tag: "stop", prompt: item.prompt })),
          "stop",
        );
        row.append(stop);
      }
      switch (why.tag) {
        case "queued":
          row.insertBefore(line("span", label, "queued"), row.lastChild);
          break;
        case "unavailable":
          row.append(line("span", label));
          article.append(line("p", why.reason, "reason"));
          break;
        case "unknown":
          article.append(
            line("p", label + " · " + why.attempt_id, "reason"),
            lookup(why.attempt_id),
          );
          break;
        case "approval": {
          row.insertBefore(line("span", label), row.lastChild);
          article.append(question(why));
          break;
        }
      }
      break;
    }
  }
  return article;
}
function atBottom() {
  return scroll.scrollHeight - scroll.scrollTop - scroll.clientHeight < 42;
}
function follow() {
  scroll.scrollTop = scroll.scrollHeight;
  el("latest").hidden = true;
}
scroll.onscroll = () => {
  el("latest").hidden = atBottom();
};
el("latest").onclick = follow;
function inProgress(i: T_Entry) {
  return (
    i.state.tag === "waiting" ||
    i.state.tag === "sending" ||
    i.state.tag === "running" ||
    i.state.tag === "held"
  );
}
function history(record: T_RecordPage) {
  const waiting = record.items.filter(inProgress);
  el("queue").textContent = "Queue · " + waiting.length;
  const items =
    tab === "history"
      ? record.items
      : tab === "queue"
        ? waiting
        : record.items.filter((i) => i.state.tag !== "delivered");
  const key = JSON.stringify([
    tab,
    items,
    record.summary,
    record.worker,
    unresolved(selected).some((q) => q.tag === "resume"),
  ]);
  if (rendered === key) return;
  rendered = key;
  const bottom = latest || atBottom();
  const previous = scroll.scrollTop;
  const nodes = items.map(entry);
  if (
    record.worker !== undefined &&
    !items.some((item) => item.state.tag === "running")
  ) {
    const controls = line("div", "", "row");
    workerControls(controls, record.worker);
    nodes.push(controls);
  }
  const start = record.summary.start;
  if (start.tag === "unknown") {
    const status = line(
      "div",
      startLabels[start.tag] + " · " + start.attempt_id + " ",
      "reason",
    );
    status.append(lookup(start.attempt_id));
    nodes.unshift(status);
  } else if (start.tag !== "ready")
    nodes.unshift(
      line("p", startLabels[start.tag] + " · " + start.reason, "reason"),
    );
  if (nodes.length === 0)
    nodes.push(
      line(
        "p",
        tab === "history"
          ? "No prompts yet. Send the first one below."
          : tab === "queue"
            ? "Nothing is waiting."
            : "No outstanding issues.",
        "empty",
      ),
    );
  if (
    tab === "queue" &&
    start.tag === "ready" &&
    !unresolved(selected).some((q) => q.tag === "resume")
  ) {
    const controls = line(
      "div",
      "Resume the session without resending stopped prompts. ",
      "reason",
    );
    controls.append(
      button("Resume", () => run(change({ tag: "resume" })), "option"),
    );
    nodes.push(controls);
  }
  thread.replaceChildren(...nodes);
  if (bottom) follow();
  else {
    scroll.scrollTop = previous;
    el("latest").hidden = atBottom();
  }
  latest = false;
}
for (const id of ["history", "queue", "reasons"]) {
  el(id).onclick = () => {
    tab = id;
    latest = true;
    render();
  };
}
let shownPending = "";
function recovery() {
  const changes = unresolved(selected).filter(
    (q) => visible(q) || page?.summary.session === q.session,
  );
  const key = JSON.stringify(changes.map((q) => [q, submitting.has(q)]));
  if (key === shownPending) return;
  shownPending = key;
  const panel = el("uncertain");
  panel.hidden = changes.length === 0;
  panel.replaceChildren();
  for (const q of changes) {
    const row = line(
      "div",
      progressLabel(q, submitting.has(q)) + "\n" +
        description(q),
    );
    row.append(
      button("Send again", () => run(submit(q, true)), "lookup"),
      button(
        "Dismiss",
        () => {
          if (
            window.confirm(
              "Remove the local copy? This does not cancel a change that reached the service.",
            )
          ) {
            remove(q);
            render();
          }
        },
        "dismiss",
      ),
    );
    panel.append(row);
  }
  if (changes.length > 0)
    panel.append(button("Check history", () => run(refresh()), "lookup"));
}
function render() {
  list();
  el("title").textContent = selected === "" ? "New session" : title(selected);
  el("provider").textContent = title(selected) === selected ? (page?.summary.provider ?? "") : selected;
  for (const id of ["history", "queue", "reasons"])
    el(id).setAttribute("aria-pressed", String(tab === id));
  if (page !== undefined) history(page);
  else el("queue").textContent = "Queue";
  recovery();
  const locked = busy() || !fresh || page?.summary.start.tag !== "ready";
  el<HTMLButtonElement>("send").disabled = locked || text.value.trim() === "";
  el<HTMLButtonElement>("createButton").disabled = busy() || disconnected;
  source.disabled = active.has("");
  for (const field of [first, name]) field.readOnly = active.has("");

  for (const b of document.querySelectorAll(
    "article button, .reason button, #uncertain button, .end",
  )) {
    if (b instanceof HTMLButtonElement)
      b.disabled =
        disconnected ||
        busy() ||
        (b.classList.contains("end")
          ? !fresh
          : !b.classList.contains("lookup") && locked);
  }
  el("hint").textContent = busy()
    ? "Waiting for the service…"
    : !fresh
      ? "Waiting for history…"
      : locked
        ? "Check the session status before continuing."
        : phone.matches
          ? ""
          : "Ctrl / ⌘ + Enter to send";
}

async function refresh() {
  clearTimeout(timer);
  const token = ++revision;
  const id = selected;
  if (busy() || document.hidden) return;
  if (signedOut()) return;
  try {
    const [ls, result] = await Promise.allSettled([
      command({ tag: "list" }),
      id === "" ? undefined : command({ tag: "history", session: id }),
    ]);
    if (token !== revision || signedOut()) return;
    if (ls.status === "fulfilled" && ls.value.tag === "listing") {
      await refreshAccount();
      if (token !== revision || signedOut() || !showSessions()) return;
      if (!listedOnce) {
        previous = openDrafts(owner());
        listedOnce = true;
        loadPending();
      }
      sessions = ls.value.sessions;
      list();
    } else if (id === "") {
      if (ls.status === "rejected") throw ls.reason;
      throw new Error("List unavailable");
    }
    if (result.status === "rejected") throw result.reason;
    const record = result.value;
    if (record?.tag === "record") {
      rememberTitle(record);
      page = record;
      if (record.worker?.state === "ended" && messages.get(id) === endNotice) {
        messages.delete(id);
        show("notice", "");
      }
      fresh = true;
      for (const q of unresolved(id)) if (confirmed(page, q)) remove(q);
    }
    run(nextTitle(sessions.map((s) => s.session), id, list));
    disconnected = false;
    el("live").textContent = "Live";
    el("live").className = "online";
    if (!initialized) {
      choose(
        previous ?? [...pending.values()].find(visible)?.session ??
          sessions[0]?.session ??
          "",
      );
      return;
    }
    render();
  } catch (e) {
    if (token !== revision || signedOut()) return;
    if (!listedOnce) {
      show("accessMessage", e instanceof Refused
        ? "You don’t have access to these sessions."
        : "Can’t reach your sessions. Trying again…");
      disconnected = true;
      return;
    }
    disconnected = !(e instanceof Refused);
    el("live").textContent = !disconnected
      ? "Read refused"
      : navigator.onLine
        ? "Reconnecting"
        : "Offline";
    el("live").className = "";
    fresh = false;
    if (e instanceof Refused) show("notice", e.message);
    render();
  } finally {
    if (token === revision && !signedOut())
      timer = window.setTimeout(
        () => run(refresh()),
        disconnected || (!fresh && selected !== "") ? 3500 : 1500,
      );
  }
}
// Only reads run on reconnect. An in-flight change retains its operation and
// text until the original response or history gives an answer.
window.addEventListener("offline", () => {
  revision++;
  disconnected = true;
  fresh = false;
  el("live").textContent = "Offline";
  el("live").className = "";
  clearTimeout(timer);
  timer = window.setTimeout(() => run(refresh()), 3500);
  render();
});
window.addEventListener("online", () => run(refresh()));
window.addEventListener("pageshow", (event) => {
  if (event.persisted) run(refresh());
});
document.addEventListener("visibilitychange", () => run(refresh()));

async function inspect(id: string, operation: string) {
  if (busy()) return;
  active.add(id);
  revision++;
  render();
  try {
    const answer = await command({ tag: "lookup", session: id, operation });
    if (selected === id && answer.tag === "lookup_result") {
      page = answer.record;
      for (const q of unresolved(id)) if (confirmed(page, q)) remove(q);
      fresh = true;
      show("notice", "");
    }
  } catch (e) {
    if (selected === id)
      show(
        "notice",
        e instanceof Refused || e instanceof InProgress
          ? e.message
          : "Could not check the outcome. No change was sent.",
      );
  } finally {
    active.delete(id);
    if (selected === id) {
      render();
      run(refresh());
    }
  }
}

async function change(action: Change) {
  const session = action.tag === "create" ? action.session : selected;
  if (action.tag !== "create" && !fresh) return;
  const q = writeRequest({
    ...action,
    session,
    operation: crypto.randomUUID(),
  });
  if (q === undefined) {
    show(
      "notice",
      "Not accepted · Check the ID and the 8,192 character prompt limit.",
    );
    return;
  }
  if (unresolved(session).some((old) => sameAction(old, q))) {
    show(
      "notice",
      "This change is still unconfirmed. Use Send again on the saved change.",
    );
    return;
  }
  await submit(q, false);
}

const endNotice = "End requested. Check the worker state for confirmation.";
async function submit(q: Write, retry: boolean) {
  const origin = selected;
  const { session } = q;
  if (busy() || disconnected || active.has(session)) return;
  if (retry && (selected !== session || !pending.has(q.operation))) return;
  try {
    if (!retry) remember(localStorage, owner(), q);
  } catch {
    show(
      "notice",
      "Not sent · Could not save the change in this browser. Check local storage.",
    );
    return;
  }
  const creating = !retry && q.tag === "create";
  active.add(origin);
  active.add(session);
  messages.delete(origin);
  revision++;
  render();
  show("notice", "");
  let submitted = false;
  try {
    await command(q);
    if (q.tag === "end_worker") {
      messages.set(origin, endNotice);
      if (selected === origin) show("notice", endNotice);
    }
    remove(q);
    submitted = true;
  } catch (e) {
    if (e instanceof Refused) {
      if (!retry) remove(q);
      if (e instanceof Expired && !retry) notSent(origin);
      const message = "Not accepted · " + e.message;
      messages.set(origin, message);
      if (selected === origin) show("notice", message);
    } else {
      pending.set(q.operation, q);
      if (e instanceof InProgress) submitting.add(q);
      else submitting.delete(q);
      submitted = true;
    }
  } finally {
    active.delete(origin);
    active.delete(session);
    if (submitted && creating) clearDraft("");
    if (submitted && !retry && q.tag === "prompt") clearDraft(session, q.text);
    if (submitted && creating && selected === origin) choose(session);
    else {
      if (selected === session && submitted) {
        latest = q.tag === "prompt";
        fresh = false;
      }
      render();
      run(refresh());
    }
  }
}
el<HTMLFormElement>("create").onsubmit = (e) => {
  e.preventDefault();
  const session = name.value.trim();
  if (
    session === "" ||
    source.value.trim() === "" ||
    unresolved(session).some((q) => q.tag === "create")
  ) {
    show("notice", "Choose an available session ID and provider.");
    return;
  }
  run(
    change({
      tag: "create",
      session,
      provider: source.value.trim(),
      ...(first.value.trim() === "" ? {} : { first: first.value }),
    }),
  );
};
let choosingQueue = false;
async function sendPrompt() {
  if (choosingQueue) return;
  const record = page;
  const prompts = record?.stopped_queue?.prompts;
  const session = selected;
  const draft = text.value;
  if (record === undefined || prompts === undefined || prompts.length === 0)
    return change({ tag: "prompt", text: draft });
  choosingQueue = true;
  try {
    const texts = await waitingTexts(record);
    if (selected !== session || text.value !== draft) return;
    const action = await askQueue(texts);
    if (action === undefined || selected !== session || text.value !== draft)
      return;
    await change({
      tag: "prompt",
      text: draft,
      after_stop: { action, prompts },
    });
  } finally {
    choosingQueue = false;
  }
}
el<HTMLFormElement>("compose").onsubmit = (e) => {
  e.preventDefault();
  if (!el<HTMLButtonElement>("send").disabled) run(sendPrompt());
};
text.oninput = () => {
  el<HTMLButtonElement>("send").disabled =
    busy() ||
    !fresh ||
    page?.summary.start.tag !== "ready" ||
    text.value.trim() === "";
};
text.onkeydown = (e) => {
  if (e.key === "Enter" && (e.ctrlKey || e.metaKey) && !e.isComposing) {
    e.preventDefault();
    el<HTMLFormElement>("compose").requestSubmit();
  }
};
drawer(!phone.matches);
run(refresh());
