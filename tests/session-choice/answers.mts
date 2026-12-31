// The questions and approvals of the released Codex adapter, as recorded from the
// real worker, answered in the page by hand. The stand-in plays one session.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import type { Locator, Page } from "playwright";

type Json = Readonly<Record<string, unknown>>;
interface Asked {
  readonly name: string;
  readonly request: {
    readonly event?: string;
    readonly request_id: string;
    readonly tool_call: unknown;
    readonly options: readonly {
      readonly optionId: string;
      readonly name: string;
      readonly kind?: string;
    }[];
  };
  readonly content?: Readonly<Record<string, unknown>>;
  readonly secret?: boolean;
}
interface Step extends Asked {
  /** What the service has to receive. */
  readonly option: string;
}
const recorded = JSON.parse(
  readFileSync(new URL("../../next/gui/fixture/forms.json", import.meta.url), "utf8"),
) as readonly Asked[];
const form = (name: string): Asked => {
  const found = recorded.find((row) => row.name === name);
  assert(found, name);
  return found;
};
const steps: readonly Step[] = [
  ...recorded.flatMap((row): Step[] =>
    row.content !== undefined || row.name === "web page"
      ? [{ ...row, option: "accept" }]
      : row.secret === true
        ? [{ ...row, option: "decline" }]
        : row.request.options.map(({ optionId }) => ({ ...row, option: optionId })),
  ),
  { ...form("several"), option: "decline" },
  { ...form("free text"), name: "too long", option: "decline" },
  { ...form("single choice"), name: "stop", option: "" },
].map((row, at) => ({ ...row, request: { ...row.request, request_id: "ask-" + String(at) } }));

export const freeText = steps.filter(step => step.name === "free text");
export const asking = "n-asks";
export class Questions {
  #at = 0;
  #stopped = false;
  readonly taken: Json[] = [];
  readonly #steps: readonly Step[];
  constructor(asked: readonly Step[] = steps) {
    this.#steps = asked;
  }
  get open(): Step | undefined {
    return this.#stopped ? undefined : this.#steps[this.#at];
  }
  get counts(): Json {
    const question = this.open?.request.options.some(({ optionId }) => optionId === "accept");
    return this.open === undefined
      ? {}
      : { activity: "busy", approvals: question ? 0 : 1, questions: question ? 1 : 0 };
  }
  item(): Json {
    const open = this.open;
    if (open === undefined)
      return { prompt: "ask", text: "Ask me", state: { tag: "ended", reason: "stopped" } };
    const { request_id: request, options } = open.request;
    return {
      prompt: "ask",
      text: "Ask me",
      state: {
        tag: "running",
        approval: {
          tag: "approval",
          epoch: 1,
          sequence: 10 + this.#at,
          request,
          question: "question",
          options: options.map(({ optionId }) => optionId),
        },
      },
    };
  }
  play(put: (event: unknown) => void): void {
    put({ event: "turn_started", turn_id: "ask", command_id: "ask" });
    this.#steps.slice(0, this.#at + 1).forEach(({ request }, at) => {
      put(request);
      const answer = this.taken[at];
      if (answer !== undefined)
        put({
          event: "permission_resolved",
          request_id: request.request_id,
          option_id: answer["option"],
        });
    });
    if (!this.#stopped) return;
    put({ event: "permission_resolved", request_id: this.#request(), option_id: null });
    put({ event: "turn_ended", turn_id: "ask", stop_reason: "cancelled" });
  }
  #request(): string {
    return this.#steps[this.#at]?.request.request_id ?? "";
  }
  approve(asked: Json): boolean {
    if (this.open === undefined || asked["request"] !== this.#request()) return false;
    this.taken.push(asked);
    this.#at++;
    return true;
  }
  stop(): void {
    this.#stopped = true;
  }
}

async function fill(
  card: Locator,
  content: Readonly<Record<string, unknown>>,
  step: Step,
): Promise<void> {
  interface Property {
    readonly title?: string;
    readonly items?: {
      readonly anyOf?: readonly { readonly const: string; readonly title: string }[];
    };
  }
  const call = step.request.tool_call as {
    _cowboy: { elicitation: { requestedSchema: { properties: Record<string, Property> } } };
  };
  const { properties } = call._cowboy.elicitation.requestedSchema;
  const named = (id: string, value: unknown): string =>
    properties[id]?.items?.anyOf?.find((choice) => choice.const === value)?.title ?? String(value);
  for (const [id, value] of Object.entries(content)) {
    const title = properties[id]?.title ?? id;
    const box = card.getByRole("textbox", { name: title, exact: true });
    const number = card.getByRole("spinbutton", { name: title, exact: true });
    if ((await box.count()) > 0) await box.fill(String(value));
    else if ((await number.count()) > 0) await number.fill(String(value));
    else {
      const group = card.locator(
        `[role=radiogroup][aria-label="${title}"], [role=group][aria-label="${title}"]`,
      );
      for (const pick of Array.isArray(value) ? value : [value === true ? title : value])
        await group.getByText(named(id, pick), { exact: true }).first().click();
    }
  }
}

export async function answerAll(page: Page, phone: boolean, asks: Questions): Promise<void> {
  const until = async (what: string, check: () => boolean | Promise<boolean>): Promise<void> => {
    for (const end = Date.now() + 12_000; !(await check()); await page.waitForTimeout(50))
      if (Date.now() > end) throw new Error("timeout: " + what);
  };
  for (const [at, step] of steps.entries()) {
    const id = step.request.request_id;
    const card = page
      .locator(`[data-approval-target="permission:${id}"]`)
      .filter({ visible: true })
      .first();
    await card.waitFor();
    // The arrival guard starts on the first frame, which can lag DOM visibility in WebKit.
    await card.evaluate(() => new Promise<number>((resolve) => requestAnimationFrame(resolve)));
    await page.waitForTimeout(900);
    if (step.name === "stop") {
      await page
        .getByRole("button", { name: phone ? "cancel" : /stop/i, exact: phone })
        .first()
        .click();
      await page.getByRole("dialog").getByRole("button", { name: /^stop/i }).click();
      await until("stop", () => asks.open === undefined);
      await card.waitFor({ state: "detached" });
      break;
    }
    const button = (name: string): Locator => card.getByRole("button", { name }).first();
    const submit = button("Submit");
    if (step.secret === true) {
      await card.getByText("Secret input is not supported here", { exact: false }).waitFor();
      assert.equal(await submit.count(), 0, "a secret can be submitted");
      assert.equal(await card.locator("input").count(), 0, "a secret can be typed");
    } else if (step.name === "too long") {
      await card.getByRole("textbox").first().fill("x".repeat(9000));
      assert.equal((await card.getByRole("textbox").first().inputValue()).length, 9000);
      assert(await submit.isDisabled(), "a long answer can be submitted");
    } else if (step.content !== undefined && step.option === "accept")
      await fill(card, step.content, step);
    const label =
      step.option === "accept"
        ? step.name === "web page"
          ? "Done"
          : "Submit"
        : (step.request.options.find(({ optionId }) => optionId === step.option)?.name ?? "");
    await button(label).click();
    await until("answer " + step.name + " " + step.option, () => asks.taken.length > at);
    const got = asks.taken[at];
    assert.equal(got?.["option"], step.option, step.name);
    assert.deepEqual(
      got["answer"] === undefined ? undefined : JSON.parse(String(got["answer"])),
      step.option === "accept" ? step.content : undefined,
      step.name,
    );
    console.log("answered", phone ? "phone" : "desktop", step.name, step.option);
  }
  assert.equal(asks.taken.length, steps.length - 1);
}

const instruction = Array.from({ length: 300 }, (_, at) => `Step ${String(at)}: read the files.`);
const start = (at: number, last: string): Step => ({
  name: last,
  option: "allow",
  request: {
    event: "permission_request",
    request_id: "start-" + String(at),
    tool_call: {
      toolCallId: "start-" + String(at),
      kind: "execute",
      title: "MCP: matrix_execute",
      rawInput: {
        ServerName: "matrix",
        ToolName: "matrix_execute",
        Arguments: {
          action: at === 4 ? "review.start" : "sessions.create",
          arguments: { prompt: [...instruction, last].join("\n") },
          operation: "one",
        },
      },
    },
    options: [
      { optionId: "allow", name: "Allow", kind: "allow_once" },
      { optionId: "deny", name: "Deny", kind: "reject_once" },
    ],
  },
});
/** Two starts of a child session whose long instructions differ in the last line only. */
function command(at: number, key: string): Step {
  const step = start(at, "echo END-" + key);
  return { ...step, request: { ...step.request, tool_call: {
    toolCallId: "shell-" + String(at), kind: "execute", title: "Run command?",
    rawInput: { [key]: [...instruction, step.name].join("\n"), cwd: "/work" },
  } } };
}
export const starts: readonly Step[] = [
  start(0, "Then report."), start(1, "Then delete it all."),
  command(2, "command"), command(3, "CommandLine"), start(4, "Review this."),
];

/** The last line of a long instruction can be brought into view before a person allows it. */
export async function readWhole(page: Page, asks: Questions): Promise<void> {
  for (const [at, { name, request }] of starts.entries()) {
    const card = page
      .locator(`[data-approval-target="permission:${request.request_id}"]`)
      .filter({ visible: true })
      .first();
    await card.waitFor();
    if (at === 4) assert.match(await card.innerText(), /luna-6-low/);
    await card.evaluate(() => new Promise<number>((resolve) => requestAnimationFrame(resolve)));
    await page.waitForTimeout(900);
    const seen = await card.evaluate((root, last) => {
      const walk = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
      for (let node = walk.nextNode(); node !== null; node = walk.nextNode()) {
        const from = (node.textContent ?? "").indexOf(last);
        if (from < 0) continue;
        const range = document.createRange();
        range.setStart(node, from);
        range.setEnd(node, from + last.length);
        const inside = (): boolean => {
          const line = range.getBoundingClientRect();
          let shown = line.top >= 0 && line.bottom <= innerHeight;
          for (let box = node?.parentElement; box; box = box.parentElement) {
            const { top, bottom } = box.getBoundingClientRect();
            if (getComputedStyle(box).overflowY !== "visible")
              shown &&= line.top >= top - 1 && line.bottom <= bottom + 1;
          }
          return shown;
        };
        const before = inside();
        for (let box = node.parentElement; box; box = box.parentElement)
          if (/auto|scroll/.test(getComputedStyle(box).overflowY)) box.scrollTop = box.scrollHeight;
        return { before, after: inside() };
      }
      return undefined;
    }, name);
    // The next card may keep the place the last one was scrolled to.
    assert.deepEqual(seen, { before: at === 0 ? false : seen?.before, after: true }, name);
    if (process.env["SHOTS"] !== undefined)
      await page.screenshot({ path: `${process.env["SHOTS"]}/${String(page.viewportSize()?.width)}-${String(at)}.png` });
    await card.getByRole("button", { name: "Allow" }).first().click();
    for (const end = Date.now() + 12_000; asks.taken.length <= at; await page.waitForTimeout(50))
      assert(Date.now() < end, "the answer arrives");
  }
  assert.deepEqual(asks.taken.map((row) => row["option"]), starts.map(() => "allow"));
}
