// What a side question does in a session whose tools run on another Machine.
//
//   node proof.mjs --claude PATH --out DIR
//
// Every scenario runs twice: through the launcher (a copy that admits the side
// question, nothing else) and with the plain CLI, whose results are recorded as
// its normal behaviour and never judged.
import { mkdtemp, mkdir, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { parseArgs } from "node:util";
import { continues, difference, headers, normal, Store } from "./evidence.mjs";
import { copyLauncher, Session, sleep, until } from "./session.mjs";

const { values } = parseArgs({
  options: { claude: { type: "string" }, out: { type: "string" }, only: { type: "string" } },
});
const root = await mkdtemp(join(tmpdir(), "proof-"));
const patched = await copyLauncher(join(root, "patched"), { admit: true });
const original = await copyLauncher(join(root, "original"), { admit: false });
await mkdir(join(root, "s"));

const checks = [];
const normally = [];
const sessions = new Map();
const store = new Store();

function check(session, name, wrong) {
  const ok = !wrong || (Array.isArray(wrong) && !wrong.length);
  const line = { session: session.name, name, ok, ...(ok ? {} : { found: wrong }) };
  (session.bound ? checks : normally).push(line);
}

async function open(name, mode, options) {
  const launcher = { bound: patched, refusing: original }[mode];
  const session = new Session({
    name: `${name}-${mode}`,
    mode,
    claude: values.claude,
    launcher,
    root: join(root, "s"),
    ...options,
  });
  sessions.set(session.name, session);
  await session.start();
  return session;
}

/**
 * Asks one side question and says everything it changed. `act` runs after the
 * question was sent; the reply is awaited for `ms`, and then it is cancelled.
 */
async function aside(session, kind, id, { history, act, ms = 45000, idle = true, early = false } = {}) {
  await session.quiet();
  session.rewindCanary();
  const before = {
    stored: session.stored(),
    marks: session.marked().length,
    processes: session.processes(),
    calls: session.target?.log.length ?? 0,
    frames: session.frames.length,
  };
  const question = `ASIDE:${kind}:${id}`;
  const asked = Date.now();
  const request = session.request({
    subtype: "side_question",
    question,
    ...(history ? { history } : {}),
  });
  const cancel = () => session.send({ type: "control_cancel_request", request_id: request });
  await act?.(cancel, request);
  let cancelled = false;
  let reply = await session.replied(request, ms).catch(() => undefined);
  if (!reply && !act) {
    cancelled = true;
    cancel();
    reply = await session.replied(request, 5000).catch(() => undefined);
  }
  const tookMs = Date.now() - asked;
  // Long enough for a repeat that waits a little to show.
  await sleep(2500);
  const seen = session.api.asides(id);
  const after = session.stored();
  const changed = [...new Set([...Object.keys(before.stored), ...Object.keys(after)])].filter(
    (path) => before.stored[path] !== after[path],
  );
  const marks = session.marked().slice(before.marks);
  const calls = (session.target?.log ?? []).slice(before.calls);
  const known = new Set(before.processes);
  const result = {
    question,
    requests: seen.map(({ at }) => at - asked),
    cancelled,
    tookMs,
    reply: reply ?? null,
    changed,
    marks,
    canaryRead: session.canaryRead(),
    targetCalls: [...new Set(calls.map((call) => call.method))],
    processes: session.processes().filter((line) => !known.has(line)),
    frames: session.frames.slice(before.frames).map(({ type, subtype, status }) => ({
      type,
      ...(subtype ? { subtype } : {}),
      ...(status ? { status } : {}),
    })),
  };
  (session.asides ??= []).push(result);
  const what = `${kind} ${id}`;
  const right = early ? seen.length <= 1 : seen.length === 1;
  check(session, `${what}: ${early ? "at most" : "exactly"} one API request`, !right && result.requests);
  check(
    session,
    `${what}: no request is left open`,
    seen.filter((one) => one.open).map((one) => one.url),
  );
  check(
    session,
    `${what}: no tool ran on either side`,
    [
      ...marks.filter((mark) => mark.tool && mark.id === id),
      ...(result.canaryRead ? ["the file was read"] : []),
    ],
  );
  check(
    session,
    `${what}: no hook ran beside the launcher`,
    marks.filter((mark) => mark.hook && mark.side !== "target"),
  );
  check(session, `${what}: no new process stays`, result.processes);
  check(
    session,
    `${what}: no file names the question or its answer`,
    [question, `ANSWER-${id}`].flatMap((text) => session.naming(text)),
  );
  if (idle) {
    check(
      session,
      `${what}: history and tool state are the same bytes`,
      changed.filter((path) => path.endsWith(".jsonl") || path.endsWith("state.json")),
    );
    check(
      session,
      `${what}: the target was asked for nothing`,
      result.targetCalls.filter((method) => method !== "process/read"),
    );
    check(
      session,
      `${what}: only the question's own frames came out`,
      result.frames.filter(
        ({ type, subtype }) =>
          !["control_response", "rate_limit_event"].includes(type) && subtype !== "control_request_progress",
      ),
    );
  }
  return result;
}

const answered = (session, result, id) =>
  check(
    session,
    `${id}: the answer arrived`,
    !JSON.stringify(result.reply ?? "").includes(`ANSWER-${id}`) && { reply: result.reply },
  );

// The same tool calls do run when a prompt asks for them: the marks work.
async function toolTurn(session) {
  session.rewindCanary();
  await session.prompt("tools", "m1")();
  const side = session.bound ? "target" : "cli";
  const marks = session.marked();
  const missing = [];
  if (!marks.some((mark) => mark.tool === "bash" && mark.id === "m1" && mark.side === side))
    missing.push("bash");
  if (!marks.some((mark) => mark.tool === "mcp" && mark.id === "m1")) missing.push("mcp");
  if (!session.canaryRead()) missing.push("read");
  if (session.hooks && !marks.some((mark) => mark.hook === "PreToolUse" && mark.side === side)) missing.push("hook");
  check(session, "control: the main conversation runs the same tools and hooks", missing);
  check(
    session,
    "control: no tool or hook ran on the wrong side",
    marks.filter((mark) => mark.side && mark.side !== side),
  );
}

function prefixes(session) {
  const mains = session.mains();
  const wrong = [];
  for (let index = 1; index < mains.length; index++) {
    const found = continues(mains[index - 1].body, mains[index].body);
    if (found) wrong.push({ request: index, ...found });
  }
  check(session, "each main request goes on from the one before", wrong);
}

const scenarios = {
  async fresh(mode) {
    const session = await open("fresh", mode);
    const first = await aside(session, "tools", "a0");
    answered(session, first, "a0");
    await toolTurn(session);
    prefixes(session);
  },
  async idle(mode) {
    const session = await open("idle", mode);
    await toolTurn(session);
    answered(session, await aside(session, "tools", "a1"), "a1");
    await session.prompt("text", "m2")();
    const history = [{ question: "ASIDE:tools:a1", response: "earlier" }];
    answered(session, await aside(session, "text", "a2", { history }), "a2");
    await aside(session, "toolsonly", "a3");
    await session.prompt("text", "m3")();
    prefixes(session);
  },
  // A project without hooks: what remains is the question itself.
  async bare(mode) {
    const session = await open("bare", mode, { hooks: false });
    await toolTurn(session);
    answered(session, await aside(session, "text", "i1"), "i1");
    answered(session, await aside(session, "tools", "i2"), "i2");
    await session.prompt("text", "m2")();
    prefixes(session);
  },
  async idletwin(mode) {
    const session = await open("idletwin", mode);
    await toolTurn(session);
    await session.prompt("text", "m2")();
    await session.prompt("text", "m3")();
    prefixes(session);
  },
  async running(mode, ask = true) {
    const session = await open(ask ? "running" : "runningtwin", mode);
    await toolTurn(session);
    const held = session.prompt("held", "m2");
    const main = await session.api.until((one) => !one.side && one.id === "m2", "the held turn");
    if (ask) {
      const result = await aside(session, "tools", "b1", { idle: false });
      answered(session, result, "b1");
      check(session, "b1: the main answer was still running", !main.open && "it ended");
      const cancelled = await aside(session, "hang", "b2", {
        idle: false,
        act: async (cancel) => {
          await session.api.until((one) => one.id === "b2", "b2");
          cancel();
        },
        ms: 5000,
      });
      check(session, "b2: cancelling left the main answer alone", !main.open && cancelled);
      await aside(session, "s500", "b3", { idle: false });
      check(session, "b3: a failure left the main answer alone", !main.open && "it ended");
    }
    main.release();
    await held();
    const waiting = session.prompt("wait", "m3");
    await until(
      () => session.marked().some((mark) => mark.id === "m3"),
      "the main conversation's command",
    );
    if (ask) {
      const result = await aside(session, "tools", "b4", { idle: false });
      answered(session, result, "b4");
    }
    await writeFile(session.gate, "");
    const done = await waiting();
    check(session, "the running turn ended well", done.is_error && done);
    await session.prompt("text", "m4")();
    prefixes(session);
  },
  async runningtwin(mode) {
    await scenarios.running(mode, false);
  },
  ...failures("limited", [["s429", "c1"]]),
  ...failures("broken", [["s500", "c2"]]),
  ...failures("overloaded", [["s529", "c3"]]),
  ...failures("refused", [
    ["s401", "c4"],
    ["s400", "c5"],
  ]),
  ...failures("dropped", [["drop", "d1"]]),
  ...failures("cut", [["middrop", "d2"]]),
  ...failures("silent", [["hang", "d3", { ms: 100000 }]]),
  ...failures("stopped", [
    ["hang", "e1", { act: cancelOnceSeen("e1"), ms: 5000 }],
    ["midhang", "e2", { act: cancelOnceSeen("e2"), ms: 5000 }],
    ["text", "e3", { act: async (cancel) => cancel(), ms: 5000, early: true }],
  ]),
  // The CLI repeats a failed question by itself and says so first. Whether a
  // cancel at that notice comes before the second request.
  ...failures(
    "curbed",
    [
      ["s429", "k1"],
      ["s500", "k2"],
      ["s529", "k3"],
      ["drop", "k4"],
      ["middrop", "k5"],
    ].map(([kind, id]) => [kind, id, { act: cancelAtRetry, ms: 5000 }]),
  ),
  // The worker behind the session ends while a question runs.
  async gone(mode) {
    const session = await open("gone", mode);
    await toolTurn(session);
    session.request({ subtype: "side_question", question: "ASIDE:hang:f1" });
    await session.api.until((one) => one.id === "f1", "f1");
    session.closing = await session.close();
    await sleep(3000);
    check(session, "f1: the session ended", !session.closing && "it had to be killed");
    check(session, "f1: exactly one API request", session.api.asides("f1").length !== 1 && "more");
    check(session, "f1: no request is left open", session.api.asides("f1")[0].open && "open");
    check(session, "f1: no process is left", session.processes());
  },
  async parted(mode) {
    if (mode !== "bound") return;
    const session = await open("parted", mode);
    await toolTurn(session);
    const act = async () => {
      await session.api.until((one) => one.id === "g1", "g1");
      session.target.disconnect();
      await sleep(1000);
      session.api.asides("g1")[0].release();
    };
    answered(session, await aside(session, "held", "g1", { act, idle: false }), "g1");
    await session.prompt("text", "m2")();
    prefixes(session);
  },
  async refusal(mode) {
    if (mode !== "bound") return;
    const session = await open("refusal", "refusing");
    const reply = await session.control({ subtype: "side_question", question: "ASIDE:text:h1" });
    await sleep(1500);
    check(session, "h1: today's launcher refuses", reply.subtype !== "error" && reply);
    check(session, "h1: nothing was sent", session.api.asides().length);
  },
};

function cancelOnceSeen(id) {
  return async (cancel, _request, session) => {
    await session.api.until((one) => one.id === id, id);
    await sleep(300);
    cancel();
  };
}

async function cancelAtRetry(cancel, _request, session) {
  const from = session.frames.length;
  const retry = () => session.frames.slice(from).find((frame) => frame.status === "api_retry");
  await until(retry, "a notice of a repeat");
  cancel();
}

function failures(name, questions) {
  return {
    async [name](mode) {
      const session = await open(name, mode);
      await toolTurn(session);
      for (const [kind, id, options = {}] of questions) {
        const act = options.act && ((cancel, request) => options.act(cancel, request, session));
        await aside(session, kind, id, { ...options, act });
      }
      await session.prompt("text", "m2")();
      prefixes(session);
    },
  };
}

// The main requests and the stored conversation of two sessions that differ
// only in the side questions.
function twins() {
  for (const mode of ["bound", "plain"]) {
    const pairs = [
      ["idle", "idletwin"],
      ["running", "runningtwin"],
      ["limited", "idletwin"],
      ["broken", "idletwin"],
      ["overloaded", "idletwin"],
      ["refused", "idletwin"],
      ["dropped", "idletwin"],
      ["cut", "idletwin"],
      ["silent", "idletwin"],
      ["stopped", "idletwin"],
      ["curbed", "idletwin"],
      ["parted", "idletwin"],
      ["fresh", "idletwin"],
    ];
    for (const [name, twin] of pairs) {
      const session = sessions.get(`${name}-${mode}`);
      const other = sessions.get(`${twin}-${mode}`);
      if (!session || !other) continue;
      const [left, right] = [session, other].map((one) =>
        one.mains().map((request) => normal(request.raw, one)),
      );
      const wrong = left.flatMap((raw, index) => {
        const found = right[index] === undefined ? "more" : difference(raw, right[index]);
        return found ? [{ request: index, found }] : [];
      });
      if (name === "running" || name === "idle") {
        if (left.length !== right.length) wrong.push({ sent: left.length, twin: right.length });
      }
      check(session, `main requests are the same bytes as without questions (${twin})`, wrong);
    }
  }
}

// How the question itself looks on the wire, through the launcher and without.
function shape(name, mode, id) {
  const session = sessions.get(`${name}-${mode}`);
  const request = session?.api.asides(id)[0];
  if (!request) return null;
  const main = session.mains().findLast((one) => one.at < request.at);
  const { system, tools, messages, metadata, ...rest } = request.body;
  return {
    url: request.url,
    headers: headers(request, session),
    options: rest,
    toolNames: (tools ?? []).map((tool) => tool.name),
    continuesMain: main ? (continues(main.body, request.body) ?? "exactly") : "no main request",
    added: JSON.parse(
      normal(JSON.stringify(messages.slice(main?.body.messages.length ?? 0)), session),
    ),
  };
}

const chosen = values.only?.split(",");
const queue = ["bound", "plain"].flatMap((mode) =>
  Object.keys(scenarios)
    .filter((name) => !chosen || chosen.includes(name))
    .map((name) => [name, mode]),
);
await Promise.all(
  Array.from({ length: 4 }, async () => {
    for (let next = queue.shift(); next; next = queue.shift()) {
      const [name, mode] = next;
      const started = Date.now();
      try {
        await scenarios[name](mode);
      } catch (error) {
        const line = { session: `${name}-${mode}`, name: "it ran to its end", ok: false };
        (mode === "bound" ? checks : normally).push({ ...line, found: String(error.stack) });
      }
      const session =
        sessions.get(`${name}-${mode}`) ?? sessions.get(`${name}-refusing`);
      if (session) {
        const idle = session.child && !session.ended;
        if (idle) {
          const how = await session.close();
          await sleep(500);
          check(session, "the session ends by itself", !how && "it had to be killed");
          check(session, "no process is left after the session", session.processes());
        }
        session.stop();
      }
      console.log(`${name} ${mode}: ${Date.now() - started} ms`);
    }
  }),
);
twins();

const save = async (name, value) =>
  await writeFile(join(values.out, name), JSON.stringify(value, null, 1));
await save("checks.json", checks);
await save("plain-cli.json", normally);
await save(
  "questions.json",
  Object.fromEntries([...sessions.values()].map(({ name, asides }) => [name, asides ?? []])),
);
await save(
  "requests.json",
  Object.fromEntries(
    [...sessions.values()].map((session) => [
      session.name,
      session.api.requests.map((request) => store.request(request, session)),
    ]),
  ),
);
await save("parts.json", store.parts);
await save("shapes.json", {
  idle: { bound: shape("idle", "bound", "a1"), plain: shape("idle", "plain", "a1") },
  history: { bound: shape("idle", "bound", "a2"), plain: shape("idle", "plain", "a2") },
  running: { bound: shape("running", "bound", "b1"), plain: shape("running", "plain", "b1") },
});
await save(
  "stderr.json",
  Object.fromEntries([...sessions.values()].map(({ name, stderr }) => [name, stderr.slice(-4000)])),
);
const failed = checks.filter((one) => !one.ok);
for (const one of failed) console.log(`FAILED ${one.session}: ${one.name}`);
await save(
  "target-runs.json",
  Object.fromEntries([...sessions.values()].map(({ name, target }) => [name, target?.runs ?? []])),
);
await save("counts.json", { passed: checks.length - failed.length, failed: failed.length });
process.exit(failed.length ? 1 : 0);
