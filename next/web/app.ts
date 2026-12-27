import type {
  Entry as T_Entry,
  Page as T_RecordPage,
  Summary as T_Summary,
  Request as T_Request,
} from "./preview.ts";
import { approval, command, Refused } from "./api.ts";

function el<T extends HTMLElement = HTMLElement>(id: string): T {
  const node = document.querySelector<T>("#" + id);
  if (node === null) throw new Error("Missing " + id);
  return node;
}
function line(tag: string, text: string, style = ""): HTMLElement {
  const node = document.createElement(tag);
  node.textContent = text;
  node.className = style;
  return node;
}
function button(
  text: string,
  action: () => void,
  style = "",
): HTMLButtonElement {
  const b = document.createElement("button");
  b.type = "button";
  b.className = style;
  b.textContent = text;
  b.onclick = action;
  return b;
}
function show(id: string, message: string) {
  const node = el(id);
  node.hidden = message === "";
  node.textContent = message;
}
const name = el<HTMLInputElement>("name"),
  source = el<HTMLInputElement>("source");
const first = el<HTMLTextAreaElement>("first"),
  text = el<HTMLTextAreaElement>("text");
const scroll = el("scroll"),
  thread = el("thread");
const phone = matchMedia(
  "(max-width: 720px), (pointer: coarse) and (max-width: 1024px)",
);
const drafts = new Map<string, string>();
const pending = new Map<
  string,
  {
    readonly operation: string;
    readonly action: Change;
    readonly text: string;
  }
>();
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
  if (e.key === "Escape" && phone.matches) {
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
  if (selected !== "") drafts.set(selected, text.value);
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
  text.value = drafts.get(id) ?? "";
  show("notice", messages.get(id) ?? "");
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
  const missing = [...pending.keys()].filter(
    (id) => !sessions.some((x) => x.session === id),
  );
  const key = JSON.stringify([sessions, selected, missing]);
  if (listed === key) return;
  listed = key;
  el("total").textContent = String(sessions.length);
  const nodes = sessions.map((s) => {
    const b = button("", () => choose(s.session));
    b.append(
      line("strong", s.session),
      line(
        "span",
        s.paused === true
          ? "Paused"
          : s.start.tag === "ready"
            ? s.provider
            : "Start " + s.start.tag,
      ),
    );
    if (s.session === selected) b.setAttribute("aria-current", "page");
    return b;
  });
  for (const id of missing)
    nodes.push(button(id + " · Unknown", () => choose(id)));
  el("list").replaceChildren(...nodes);
  if (nodes.length === 0) el("list").append(line("p", "No sessions yet."));
}

function lookup(id: string) {
  return button("Check status", () => run(inspect(selected, id)), "lookup");
}
function entry(item: T_Entry): HTMLElement {
  const article = document.createElement("article");
  const row = line("div", "", "row");
  article.setAttribute("aria-label", "Prompt " + item.prompt);
  row.append(line("strong", "You"));
  article.append(row, line("p", item.text, "body"));
  const state = item.state;
  switch (state.tag) {
    case "sending":
    case "running":
    case "ended":
      row.append(
        line(
          "span",
          state.tag === "sending"
            ? "Being sent"
            : state.tag === "running"
              ? "Running"
              : "Ended without a reply",
        ),
      );
      if (state.tag !== "ended")
        row.append(
          button(
            "Stop",
            () => run(change({ tag: "stop", prompt: item.prompt })),
            "stop",
          ),
        );
      article.append(line("p", state.reason, "reason"));
      break;
    case "delivered":
      if (state.reply === "") {
        row.append(line("span", "Ended without a reply"));
        break;
      }
      row.append(line("span", "Answered", "success"));
      article.append(
        line("strong", "Reply", "reply"),
        line("p", state.reply, "body"),
      );
      break;
    case "kept":
      row.append(line("span", "Not sent"));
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
          row.insertBefore(line("span", "Waiting", "queued"), row.lastChild);
          break;
        case "unavailable":
          row.append(line("span", "Waiting"));
          article.append(line("p", why.reason, "reason"));
          break;
        case "unknown":
          article.append(
            line("p", "Delivery unknown · " + why.attempt_id, "reason"),
            lookup(why.attempt_id),
          );
          break;
        case "approval": {
          row.insertBefore(line("span", "Waiting"), row.lastChild);
          const box = line("div", "", "approval");
          box.append(
            line("strong", "Approval needed"),
            line("p", why.question, "body"),
          );
          for (const option of why.options) {
            box.append(
              button(
                option,
                () => run(change(approval(why, option))),
                "option",
              ),
            );
          }
          article.append(box);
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
    i.state.tag === "running"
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
  const key = JSON.stringify([tab, items, record.summary]);
  if (rendered === key) return;
  rendered = key;
  const bottom = latest || atBottom();
  const previous = scroll.scrollTop;
  const nodes = items.map(entry);
  const start = record.summary.start;
  if (start.tag === "unknown") {
    const status = line(
      "div",
      "Start unknown · " + start.attempt_id + " ",
      "reason",
    );
    status.append(lookup(start.attempt_id));
    nodes.unshift(status);
  } else if (start.tag !== "ready")
    nodes.unshift(
      line("p", "Start " + start.tag + " · " + start.reason, "reason"),
    );
  if (record.summary.paused === true) {
    const paused = line("div", "Paused ", "reason");
    paused.append(
      button("Resume", () => run(change({ tag: "resume" })), "option"),
    );
    nodes.unshift(paused);
  }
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
function render() {
  list();
  el("title").textContent = selected === "" ? "New session" : selected;
  el("provider").textContent = page?.summary.provider ?? "";
  for (const id of ["history", "queue", "reasons"])
    el(id).setAttribute("aria-pressed", String(tab === id));
  if (page !== undefined) history(page);
  else el("queue").textContent = "Queue";
  const uncertain = pending.get(selected);
  show(
    "uncertain",
    uncertain === undefined
      ? ""
      : "Outcome unknown · " +
          uncertain.action.tag +
          " · " +
          uncertain.operation +
          "\n" +
          uncertain.text,
  );
  if (uncertain !== undefined) {
    const kind = uncertain.action.tag;
    el("uncertain").append(
      kind === "create" || kind === "approve"
        ? lookup(uncertain.operation)
        : button("Check history", () => run(refresh()), "lookup"),
    );
  }
  const locked =
    busy() ||
    !fresh ||
    uncertain !== undefined ||
    page?.summary.start.tag !== "ready";
  el<HTMLButtonElement>("send").disabled = locked || text.value.trim() === "";
  el<HTMLButtonElement>("createButton").disabled = busy();
  for (const field of [first, name, source]) field.readOnly = active.has("");

  for (const b of document.querySelectorAll(
    "article button, .reason button, #uncertain button",
  )) {
    if (b instanceof HTMLButtonElement)
      b.disabled = busy() || (!b.classList.contains("lookup") && locked);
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
  try {
    const [ls, result] = await Promise.allSettled([
      command({ tag: "list" }),
      id === "" ? undefined : command({ tag: "history", session: id }),
    ]);
    if (token !== revision) return;
    if (ls.status === "fulfilled" && ls.value.tag === "listing") {
      sessions = ls.value.sessions;
      list();
    } else if (id === "") throw new Error("List unavailable");
    if (result.status === "rejected") throw result.reason;
    const record = result.value;
    if (record?.tag === "record") {
      page = record;
      fresh = true;
      const p = pending.get(id);
      if (p !== undefined && observed(page, p.action, p.operation))
        pending.delete(id);
    }
    el("live").textContent = "Live";
    el("live").className = "online";
    if (!initialized) {
      choose(sessions[0]?.session ?? "");
      return;
    }
    render();
  } catch (e) {
    if (token !== revision) return;
    el("live").textContent = "Reconnecting";
    el("live").className = "";
    if (!initialized) {
      initialized = true;
      el("welcome").hidden = false;
    }
    fresh = false;
    if (e instanceof Refused) show("notice", e.message);
    render();
  } finally {
    if (token === revision)
      timer = window.setTimeout(
        () => run(refresh()),
        fresh || selected === "" ? 1500 : 3500,
      );
  }
}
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
      if (pending.get(id)?.operation === operation) pending.delete(id);
      fresh = true;
      show("notice", "");
    }
  } catch (e) {
    if (selected === id)
      show(
        "notice",
        e instanceof Refused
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

type FormFields<T> = {
  readonly [K in keyof T as K extends "operation" | "session"
    ? never
    : K]: T[K] extends number
    ? number
    : T[K] extends string
      ? K extends "tag"
        ? T[K]
        : string
      : string;
};
type Change =
  | FormFields<
      Extract<T_Request, { tag: "stop" | "approve" | "prompt" | "resume" }>
    >
  | (FormFields<Extract<T_Request, { tag: "create" }>> & {
      readonly session: string;
    });
// A lost reply is never permission to repeat a change. Unblock only when
// history identifies that prompt or shows the old action is no longer open.
function observed(record: T_RecordPage, action: Change, operation: string) {
  switch (action.tag) {
    case "create":
    case "prompt":
      return (
        record.items.some((i) => i.prompt === operation) ||
        (record.summary.start.tag === "unknown" &&
          record.summary.start.attempt_id === operation)
      );
    case "resume":
      return record.summary.paused === false;
    case "stop":
      return record.items.some(
        (i) => i.prompt === action.prompt && !inProgress(i),
      );
    case "approve":
      return !record.items.some(
        (i) =>
          i.state.tag === "waiting" &&
          i.state.reason.tag === "approval" &&
          i.state.reason.epoch === action.epoch &&
          i.state.reason.sequence === action.sequence &&
          i.state.reason.request === action.request,
      );
  }
}
async function change(action: Change) {
  if (busy()) return;
  const creating = action.tag === "create";
  const session = creating ? action.session : selected;
  if (pending.has(session) || (!creating && !fresh)) return;
  const operation = crypto.randomUUID();
  const original =
    action.tag === "prompt"
      ? action.text
      : creating
        ? (action.first ?? "")
        : "";
  const origin = selected;
  if (active.has(session)) return;
  active.add(origin);
  active.add(session);
  messages.delete(origin);
  revision++;
  render();
  show("notice", "");
  let submitted = false;
  try {
    await command({ ...action, operation, session });
    submitted = true;
  } catch (e) {
    if (e instanceof Refused) {
      const message = "Not accepted · " + e.message;
      messages.set(origin, message);
      if (selected === origin) show("notice", message);
    } else {
      pending.set(session, { operation, action, text: original });
      submitted = true;
    }
  } finally {
    active.delete(origin);
    active.delete(session);
    if (submitted && creating) {
      first.value = "";
      name.value = "";
    }
    if (submitted && action.tag === "prompt") {
      if (selected === session && text.value === original) text.value = "";
      if (drafts.get(session) === original) drafts.delete(session);
    }
    if (submitted && creating && selected === origin) choose(session);
    else {
      if (selected === session && submitted) {
        latest = action.tag === "prompt";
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
  if (session === "" || source.value.trim() === "" || pending.has(session)) {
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
el<HTMLFormElement>("compose").onsubmit = (e) => {
  e.preventDefault();
  if (!el<HTMLButtonElement>("send").disabled)
    run(change({ tag: "prompt", text: text.value }));
};
text.oninput = () => {
  el<HTMLButtonElement>("send").disabled =
    busy() ||
    !fresh ||
    pending.has(selected) ||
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
