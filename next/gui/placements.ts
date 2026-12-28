// The old-off shell retains the GUI's Create entry points and dialog.
// Its old installation and workspace selectors have no source after retirement.
import { record } from "../crates/service/contract.generated.ts";
import { preferences, choices, type Choice } from "./chooser.ts";
import type { Call } from "./service.ts";
import { heldButton, plainButton } from "./held.ts";
import type { Saved } from "./shelf.ts";

/** Keeps its place in the list. Only the service can open it. */
const CLOSED = "claude-code";

interface Placement extends Choice {
  readonly provider: string;
}
const providers = ["codex", "antigravity", CLOSED];
export const supported = (provider: string): boolean => providers.includes(provider);
export function placements(raw: unknown): Placement[] {
  return providers.flatMap((provider) =>
    choices(raw, provider).map((choice) => ({ ...choice, provider })),
  );
}

interface Ports {
  readonly call: Call;
  readonly saved: Saved;
  readonly create: (request: Request, remember?: () => void) => Promise<Response>;
}
const pending = "pending-create";
/** Sent on the page's global scope whenever the live line is complete. */
export const CONNECTED = "matrix-connected";
function fill(field: HTMLSelectElement, items: readonly string[]): void {
  field.replaceChildren(...Array.from(new Set(items), (name) => new Option(name, name)));
}
/** Parts of the present dialog keep their place, held. */
function later(form: HTMLElement, label: string, names: readonly string[], live?: string): void {
  const group = document.createElement("div");
  group.setAttribute("role", "group");
  group.setAttribute("aria-label", label);
  group.style.cssText = "display:flex;flex-wrap:wrap;gap:8px";
  for (const name of live === undefined ? names : [live, ...names]) {
    const button = name === live ? plainButton(name) : heldButton(name);
    if (name === live) button.setAttribute("aria-pressed", "true");
    group.append(button);
  }
  form.append(group);
}
function controls(close: HTMLButtonElement) {
  const form = document.createElement("form");
  form.dataset["serviceCreate"] = "";
  form.style.cssText =
    "padding:20px;display:grid;gap:14px;overflow:auto;max-height:86dvh;box-sizing:border-box;width:min(100%,32rem);align-self:center;margin:auto";
  const title = document.createElement("strong");
  title.textContent = "New session";
  const status = document.createElement("div");
  status.setAttribute("role", "status");
  form.append(title);
  later(form, "Type", ["Folder", "Browser"], "Session");
  function select(name: string) {
    const label = document.createElement("label");
    label.textContent = name;
    const field = document.createElement("select");
    field.setAttribute("aria-label", name);
    field.style.cssText =
      "display:block;width:100%;margin-top:4px;font-size:16px;padding:8px;min-height:44px;border-radius:6px";
    label.append(field);
    form.append(label);
    return field;
  }
  const provider = select("Provider"),
    account = select("Account"),
    project = select("Project");
  const settings = preferences(form);
  later(form, "More settings", ["Directory", "Work item", "Agent, skills and tools"]);
  const actions = document.createElement("div");
  actions.style.cssText = "display:flex;justify-content:flex-end;gap:10px";
  const cancel = document.createElement("button"),
    submit = document.createElement("button");
  cancel.textContent = "Cancel";
  cancel.type = "button";
  cancel.onclick = () => close.click();
  for (const button of [cancel, submit])
    button.style.cssText =
      "font:inherit;min-height:44px;padding:6px 14px;border-radius:8px;cursor:pointer";
  actions.append(cancel, submit);
  form.append(status, actions);
  return { form, status, provider, account, project, submit, settings };
}
function mount(dialog: HTMLElement, close: HTMLButtonElement, ports: Ports): void {
  const { form, status, provider, account, project, submit, settings } = controls(close);
  let options: Placement[] = [];
  let busy = false;
  let missed = false;
  let online = false;
  const matching = () =>
    options.filter((o) => o.provider === provider.value && o.account === account.value);
  function projects() {
    fill(
      project,
      matching().map((o) => o.project),
    );
    settings.access(matching()[0]?.modes);
  }
  function accounts() {
    fill(
      account,
      options.filter((o) => o.provider === provider.value).map((o) => o.account),
    );
    projects();
  }
  provider.onchange = accounts;
  account.onchange = projects;
  function ready(message: string) {
    busy = false;
    const check = Boolean(ports.saved.load(pending));
    for (const input of [provider, account, project])
      input.disabled = check || options.length === 0;
    submit.disabled = false;
    submit.textContent = check
      ? "Check creation"
      : options.length === 0
        ? "Reload choices"
        : "Create session";
    status.textContent = message;
  }
  function wait(message: string) {
    busy = true;
    submit.disabled = true;
    for (const input of [provider, account, project]) input.disabled = true;
    status.textContent = message;
  }
  async function load(): Promise<void> {
    if ((ports.saved.load(pending) ?? "") !== "") {
      ready("A previous creation is unconfirmed. Check its result before starting another.");
      return;
    }
    missed = true;
    online = false;
    wait("Loading choices…");
    const response = await ports.call("/v1/projects", { signal: AbortSignal.timeout(30_000) });
    if (!response.ok) {
      ready("Cannot load choices. Check your sign-in and connection.");
      // The line can have completed while this answer was on its way.
      return online ? load() : undefined;
    }
    const offer: unknown = await response.json();
    missed = false;
    settings.show(record(offer) && offer["session_options"] === true);
    options = placements(offer);
    fill(
      provider,
      options.map((o) => o.provider),
    );
    if (!options.some((o) => o.provider === CLOSED)) {
      const closed = new Option(CLOSED + " · not open yet", CLOSED);
      closed.disabled = true;
      provider.append(closed);
    }
    accounts();
    ready(options.length === 0 ? "No compatible provider, account and project are available." : "");
  }
  async function send() {
    if (busy) return;
    const prior = ports.saved.load(pending) ?? "";
    if (prior === "" && options.length === 0) return load();
    const choice = matching().find((o) => o.project === project.value);
    if (prior === "" && choice === undefined) {
      ready("Choose a project for this account.");
      return;
    }
    const operation = prior === "" ? crypto.randomUUID() : prior;
    wait(prior !== "" ? "Checking creation…" : "Creating session…");
    const body =
      prior !== "" || choice === undefined
        ? ""
        : JSON.stringify({
            ...settings.read(),
            provider: choice.provider,
            provider_account_id: choice.account,
            project: choice.project,
            machine_id: choice.machine,
          });
    function remember() {
      if ((ports.saved.load(pending) ?? "") !== "") throw new Error("Creation already pending");
      ports.saved.save(pending, operation);
    }
    function clear() {
      if (ports.saved.load(pending) === operation) ports.saved.save(pending, "");
    }
    const result = await ports.create(
      new Request(new URL("/api/sessions", location.href), {
        method: "POST",
        headers: {
          "content-type": "application/json",
          "idempotency-key": operation,
          ...(prior !== "" ? { "matrix-receipt-only": "1" } : {}),
        },
        body,
      }),
      prior === "" ? remember : undefined,
    );
    if (!result.ok) {
      if (result.headers.has("matrix-creation-final")) {
        clear();
        options = [];
        for (const input of [provider, account, project]) fill(input, []);
        ready(await result.text());
      } else ready("Creation is unconfirmed. Check the result without sending again.");
      return;
    }
    const raw: unknown = await result.json();
    if (
      !record(raw) ||
      typeof raw["session_id"] !== "string" ||
      !/^n-[a-zA-Z0-9-]+$/.test(raw["session_id"])
    )
      throw new Error("Unexpected receipt");
    clear();
    if (form.isConnected) location.assign("/?session=" + encodeURIComponent(raw["session_id"]));
  }
  const failed = () =>
    ready("Could not confirm the result. Check your connection and device storage.");
  function connected() {
    if (!form.isConnected) return removeEventListener(CONNECTED, connected);
    online = true;
    if (missed && !busy) load().catch(failed);
  }
  addEventListener(CONNECTED, connected);
  form.onsubmit = (event) => {
    event.preventDefault();
    send().catch(failed);
  };
  form.onkeydown = (event) => {
    if (event.key !== "Escape") event.stopPropagation();
  };
  dialog.dataset["servicePlacement"] = "";
  dialog.append(form);
  load().catch(failed);
}

export function installPlacements(ports: Ports): void {
  const style = document.createElement("style");
  style.textContent =
    "[data-service-placement] > :not([data-service-create]){display:none!important}";
  document.head.append(style);
  function scan(node: Element) {
    const grid = node.matches("[data-create-session-grid]")
      ? node
      : node.querySelector("[data-create-session-grid]");
    const dialog = grid?.closest('[role="dialog"]');
    if (!(dialog instanceof HTMLElement) || dialog.hasAttribute("data-service-placement")) return;
    const close = Array.from(dialog.querySelectorAll("button")).find(
      (b) =>
        b.getAttribute("aria-label")?.startsWith("Close Create") === true ||
        b.textContent.trim().startsWith("Cancel"),
    );
    if (close !== undefined) mount(dialog, close, ports);
  }
  const observer = new MutationObserver((changes) => {
    for (const change of changes)
      for (const node of change.addedNodes)
        if (node instanceof Element && node.isConnected) scan(node);
  });
  observer.observe(document.body, { childList: true, subtree: true });
}
