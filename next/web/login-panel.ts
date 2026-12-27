import { login, type Challenge, type LoginCommand } from "./login.ts";

const labels = {
  idle: "Ready to sign in.",
  sending: "Requesting sign-in…",
  sent: "Waiting for sign-in confirmation.",
  completed: "Signed in to Codex.",
  failed: "Sign-in failed.",
  cancelled: "Sign-in cancelled.",
};

type ElementById = <T extends HTMLElement = HTMLElement>(id: string) => T;
function challengePanel(el: ElementById, submit: (code: string) => void) {
  const challenge = el("loginChallenge"),
    url = el("loginUrl"),
    code = el("loginCode"),
    form = el<HTMLFormElement>("loginForm"),
    input = el<HTMLInputElement>("loginInput");
  const result = el("copyResult");
  function copy(value: string) {
    result.textContent = "";
    if (value === "" || Date.now() >= until) return;
    const report = (message: string) => {
      if (until > Date.now() && (value === url.textContent || value === code.textContent))
        result.textContent = message;
    };
    if (navigator.clipboard === undefined) report("Select the text to copy it.");
    else navigator.clipboard.writeText(value).then(
      () => report("Copied"),
      () => report("Select the text to copy it."),
    );
  }
  el("copyAddress").onclick = () => copy(url.textContent);
  el("copyCode").onclick = () => copy(code.textContent);
  let expiry = 0,
    until = 0;
  function erase() {
    clearTimeout(expiry);
    until = 0;
    url.removeAttribute("href");
    result.textContent = "";
    el("copyCode").hidden = true;
    url.textContent =
      code.textContent =
      el("loginExpiry").textContent =
      input.value =
        "";
    form.hidden = challenge.hidden = true;
  }
  form.onsubmit = (e) => {
    e.preventDefault();
    if (form.hidden !== false || input.value.trim() === "") return;
    if (Date.now() >= until) {
      erase();
      return;
    }
    submit(input.value);
  };
  return function show(details?: Challenge) {
    if (details === undefined) erase();
    else {
      if (
        url.textContent !== details.url ||
        code.textContent !== details.code ||
        until !== details.expires
      )
        erase();
      until = details.expires;
      if (url.textContent !== details.url) {
        url.textContent = details.url;
        url.setAttribute("href", details.url);
      }
      el("copyCode").hidden = details.code === "";
      if (code.textContent !== details.code) code.textContent = details.code;
      code.hidden = details.code === "";
      challenge.hidden = false;
      form.hidden = !details.input;
      if (!details.input) input.value = "";
      el("loginExpiry").textContent =
        "Expires at " + new Date(until).toLocaleTimeString();
      clearTimeout(expiry);
      expiry = window.setTimeout(erase, Math.max(0, until - Date.now()));
    }
  };
}

export function loginPanel(el: ElementById): (owner: string) => void {
  const dialog = el<HTMLDialogElement>("login"),
    open = el("loginOpen"),
    status = el("loginState"),
    ready = el("loginReady"),
    check = el("loginCheck"),
    cancel = el("loginCancel");
  const showChallenge = challengePanel(el, (code) =>
    send({ tag: "submit_login_code", request_id: id, code }),
  );
  let owner = "",
    id = "",
    revision = 0,
    poll = 0,
    writing = false;

  function reset() {
    revision++;
    clearTimeout(poll);
    writing = false;
    showChallenge();
    ready.hidden = cancel.hidden = check.hidden = true;
    status.textContent = "";
  }
  function dismiss() {
    reset();
    id = "";
    dialog.close();
  }
  function active() {
    return dialog.open && !document.hidden && owner !== "";
  }
  function refresh() {
    send(
      id === ""
        ? { tag: "login_status" }
        : { tag: "login_status", request_id: id },
    );
  }
  function send(q: LoginCommand) {
    if (!active() || writing) return;
    const token = ++revision;
    clearTimeout(poll);
    writing = q.tag !== "login_status";
    if (writing) {
      if (q.tag === "begin_login") id = q.operation;
      showChallenge();
      ready.hidden = cancel.hidden = check.hidden = true;
      status.textContent =
        q.tag === "begin_login"
          ? "Starting sign-in…"
          : q.tag === "cancel_login"
            ? "Requesting cancellation…"
            : "Submitting code…";
    }
    login(q, owner)
      .then((view) => {
        if (token !== revision || !active()) return;
        writing = false;
        if (view.id !== id) showChallenge();
        id = view.id;
        const pending = view.state === "sent" || view.state === "sending";
        const message =
          labels[view.state] + (view.reason === "" ? "" : " " + view.reason);
        if (status.textContent !== message) status.textContent = message;
        ready.hidden = pending;
        cancel.hidden = check.hidden = !pending;
        showChallenge(view.challenge);
        if (pending) poll = window.setTimeout(refresh, 2000);
      })
      .catch(() => {
        if (token !== revision) return;
        reset();
        status.textContent =
          "Sign-in unconfirmed. Check status before starting again.";
        check.hidden = false;
      });
  }
  el("connect").onclick = () => open.click();
  open.onclick = () => {
    if (owner === "" || dialog.open) return;
    dialog.showModal();
    status.textContent = "Checking sign-in…";
    refresh();
  };
  el("loginClose").onclick = dismiss;
  dialog.oncancel = (e) => {
    e.preventDefault();
    dismiss();
  };
  el("loginBegin").onclick = () => {
    if (ready.hidden === false)
      send({ tag: "begin_login", operation: crypto.randomUUID() });
  };
  check.onclick = refresh;
  cancel.onclick = () => {
    if (cancel.hidden === false) send({ tag: "cancel_login", request_id: id });
  };
  document.addEventListener("visibilitychange", () => {
    if (!dialog.open) return;
    if (document.hidden) reset();
    else refresh();
  });
  window.addEventListener("pagehide", dismiss);
  return (current) => {
    if (owner !== current) dismiss();
    owner = current;
    open.hidden = owner === "";
  };
}
