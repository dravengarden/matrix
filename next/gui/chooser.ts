import { array, record, decodeId, Refusal } from "../crates/service/contract.generated.ts";
import type { Json } from "./wire.ts";

export interface Mode {
  readonly value: string;
  readonly name: string;
  readonly default: boolean;
}
interface Named {
  readonly value: string;
  readonly name: string;
}
export interface Model extends Named {
  readonly efforts: readonly Named[];
  /** The effort of the model that a new session starts with. */
  readonly default?: string;
}
export interface Choice {
  /** Absent when the service cannot tell which ones the worker has. */
  readonly models?: readonly Model[];
  /** Absent when the service does not offer a choice for this account. */
  readonly modes?: readonly Mode[];
  readonly mode?: string;
  readonly model?: string;
  readonly effort?: string;
  readonly project: string;
  readonly account: string;
  readonly machine: string;
}

const id = (x: unknown): x is string => typeof x === "string" && !(decodeId(x) instanceof Refusal);

function modes(raw: unknown): readonly Mode[] | undefined {
  if (!array(raw)) return undefined;
  const list: Mode[] = [];
  for (const m of raw) {
    if (!record(m) || !id(m["value"]) || typeof m["name"] !== "string") return undefined;
    list.push({ value: m["value"], name: m["name"], default: m["default"] === true });
  }
  return list.some((m) => m.default) ? list : undefined;
}

function named(raw: unknown): Named[] {
  if (!array(raw)) return [];
  return raw.flatMap((o) =>
    record(o) && typeof o["value"] === "string" && typeof o["name"] === "string"
      ? [{ value: o["value"], name: o["name"] }]
      : [],
  );
}
function models(raw: unknown): readonly Model[] | undefined {
  if (!array(raw)) return undefined;
  const list = raw.flatMap((m) =>
    named([m]).map((model) => {
      const more = record(m) ? m : {};
      const start = more["default"];
      return {
        ...model,
        efforts: named(more["efforts"]),
        ...(typeof start === "string" ? { default: start } : {}),
      };
    }),
  );
  return list.length === 0 ? undefined : list;
}

export function choices(raw: unknown, provider: string): Choice[] {
  if (!record(raw) || !array(raw["projects"]) || !array(raw["accounts"])) return [];
  const names = new Set<string>();
  const projects: { name: string; machine: string }[] = [];
  for (const p of raw["projects"]) {
    if (!record(p) || !id(p["name"]) || !id(p["machine"]) || names.has(p["name"])) return [];
    projects.push({ name: p["name"], machine: p["machine"] });
    names.add(p["name"]);
  }
  const scopes = new Set<string>();
  const options: Choice[] = [];
  for (const a of raw["accounts"]) {
    if (!record(a) || !id(a["provider"]) || !id(a["machine"])) return [];
    const account = a["scope"];
    if (
      typeof account !== "string" ||
      !/^[A-Za-z0-9_-]{1,48}$/.test(account) ||
      scopes.has(account)
    )
      return [];
    scopes.add(account);
    if (provider === "matrix-pi-openai" && a["ready"] !== true) continue;
    if (a["ready"] === false) continue;
    const offered = modes(a["access_modes"]);
    const listed = models(a["models"]);
    if (a["provider"] === provider)
      for (const p of projects)
        if (a["machine"] === p.machine)
          options.push({
            account,
            project: p.name,
            machine: p.machine,
            ...(offered === undefined ? {} : { modes: offered }),
            ...(listed === undefined ? {} : { models: listed }),
          });
  }
  return options;
}

// The present dialog can already supply an exact selection. Otherwise let
// the person select from actual placements, never translate a source path.
export function preferences(form: HTMLElement) {
  const access = document.createElement("label");
  access.textContent = "Access";
  access.hidden = true;
  const mode = document.createElement("select");
  mode.setAttribute("aria-label", "Access");
  mode.style.cssText =
    "display:block;width:100%;margin-top:4px;font-size:16px;padding:8px;min-height:44px;border-radius:6px";
  access.append(mode);
  form.append(access);
  const box = document.createElement("fieldset");
  box.hidden = true;
  const field = (name: string) => {
    const input = document.createElement("input");
    input.placeholder = name + " (optional)";
    input.setAttribute("aria-label", name);
    input.style.cssText =
      "display:block;box-sizing:border-box;width:100%;min-height:44px;font-size:16px";
    input.maxLength = 256;
    box.append(input);
    return input;
  };
  const model = field("Model"),
    effort = field("Effort");
  form.append(box);
  const pick = (name: string) => {
    const label = document.createElement("label");
    label.textContent = name;
    label.hidden = true;
    const list = document.createElement("select");
    list.setAttribute("aria-label", name);
    list.style.cssText = mode.style.cssText;
    label.append(list);
    form.append(label);
    return { label, list };
  };
  const models = pick("Model"),
    efforts = pick("Effort");
  let offered: readonly Model[] | undefined;
  let enabled = false;
  function levels() {
    const chosen = offered?.find((m) => m.value === models.list.value);
    efforts.list.replaceChildren(
      ...(chosen === undefined || chosen.efforts.length === 0
        ? [new Option("Its own", "")]
        : chosen.efforts.map((e) => {
            const start = e.value === (chosen.default ?? "low");
            return new Option(e.name, e.value, start, start);
          })),
    );
    efforts.list.disabled = chosen === undefined || chosen.efforts.length === 0;
  }
  models.list.onchange = levels;
  function present() {
    box.hidden = !enabled || offered !== undefined;
    for (const part of [models, efforts]) part.label.hidden = !enabled || offered === undefined;
  }
  return {
    show: (on: boolean): void => {
      enabled = on;
      present();
    },
    /** What the chosen account offers. A change of the account starts at its default. */
    account: (choice: Choice | undefined): void => {
      const list = choice?.modes;
      offered = choice?.models;
      models.list.replaceChildren(
        ...(offered ?? []).map((m) => {
          const start = m.default !== undefined;
          return new Option(m.name, m.value, start, start);
        }),
      );
      levels();
      present();
      access.hidden = false;
      mode.disabled = list === undefined;
      mode.replaceChildren(
        ...(list === undefined
          ? [
              new Option("No choice yet", ""),
            ]
          : list.map((m) => new Option(m.name, m.value, m.default, m.default))),
      );
    },
    read: () => ({
      ...(mode.value === "" ? {} : { mode: mode.value }),
      ...(models.label.hidden
        ? {}
        : {
            model: models.list.value,
            ...(efforts.list.value === "" ? {} : { effort: efforts.list.value }),
          }),
      ...(box.hidden === true
        ? {}
        : {
            ...(model.value.trim() !== "" ? { model: model.value.trim() } : {}),
            ...(effort.value.trim() !== "" ? { effort: effort.value.trim() } : {}),
          }),
    }),
  };
}
export async function choose(
  options: readonly Choice[],
  body: Json,
  signal: AbortSignal,
  enabled = false,
  provider = "codex",
): Promise<Choice | undefined> {
  if (body["project"] !== undefined)
    return options.find(
      (o) =>
        o.project === body["project"] &&
        o.account === body["provider_account_id"] &&
        o.machine === body["machine_id"],
    );
  if (options.length === 0 || signal.aborted) return undefined;
  const dialog = document.createElement("dialog");
  const form = document.createElement("form");
  form.method = "dialog";
  const heading = document.createElement("h2");
  heading.textContent =
    provider === "matrix-pi-openai" ? "New Matrix Pi · OpenAI session" :
    provider === "antigravity" ? "New Antigravity session" : "New Codex session";
  form.append(heading);
  function select(label: string) {
    const field = document.createElement("label");
    const input = document.createElement("select");
    field.append(label + " ", input);
    form.append(field, document.createElement("br"));
    return input;
  }
  const projects = select("Project");
  const accounts = select("Account");
  const machine = document.createElement("p");
  for (const project of new Set(options.map((o) => o.project)))
    projects.add(new Option(project, project));
  function update() {
    const matches = options.filter((o) => o.project === projects.value);
    accounts.replaceChildren(...matches.map((o) => new Option(o.account, o.account)));
    machine.textContent = "Machine · " + (matches[0]?.machine ?? "");
  }
  const cancel = document.createElement("button");
  cancel.type = "button";
  cancel.textContent = "Cancel";
  const close = () => dialog.close();
  cancel.onclick = close;
  const create = document.createElement("button");
  create.value = "create";
  create.textContent = "Create in this project";
  const settings = preferences(form);
  settings.show(enabled);
  function chosen() {
    return options.find((o) => o.project === projects.value && o.account === accounts.value);
  }
  accounts.onchange = () => settings.account(chosen());
  projects.onchange = () => {
    update();
    settings.account(chosen());
  };
  projects.onchange(new Event("change"));
  form.append(machine, cancel, create);
  dialog.append(form);
  document.body.append(dialog);
  try {
    dialog.showModal();
    signal.addEventListener("abort", close, { once: true });
    await new Promise<void>((resolve) =>
      dialog.addEventListener("close", () => resolve(), { once: true }),
    );
    const choice =
      dialog.returnValue === "create" && !signal.aborted
        ? chosen()
        : undefined;
    return choice === undefined ? undefined : { ...choice, ...settings.read() };
  } finally {
    signal.removeEventListener("abort", close);
    dialog.remove();
  }
}
