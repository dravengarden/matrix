import { test, expect } from "bun:test";
import { Delivery } from "./dispatch.ts";
import { Memory, locks } from "./fixture/journal.ts";
import { Matrix } from "./line.ts";
import { Service, type Call } from "./service.ts";
const session = "n-1",
  ledger = "a".repeat(24),
  BUSY = "not accepted: session busy, retry with the same operation ID",
  STALE = "not accepted: The queue was paused again. Check the queue before pressing Resume.";
let seed = 1;
const rnd = () => (seed = (seed * 1103515245 + 12345) & 0x7fffffff) / 0x7fffffff;

const stats: Record<string, number> = {},
  shown: Record<string, number> = {};
// presses: 1P = page 1 Pause, 1R = page 1 Resume, 1S = page 1 full Stop
async function run(
  mode: string,
  stop: boolean,
  presses: string[],
  gap: () => number,
  bad: number,
  busyP: number,
) {
  let paused = !stop,
    stopped = stop,
    n = 0,
    mark = "0".repeat(64);
  const next = () => (mark = (++n).toString(16).padStart(64, "0"));
  const log: string[] = [],
    errors: string[] = [],
    receipts = new Map<string, Response>(),
    closed = new Set<string>();
  const R = (b: unknown, status = 200) =>
    Response.json(b, { status, headers: { "matrix-ledger": ledger } });
  const err = (rule: string) => R({ tag: "error", field: "operation", value: "", rule }, 409);
  const call =
    (me: number): Call =>
    async (_p, init) => {
      const b: { tag: string; operation: string; paused?: boolean; pause_mark?: string } =
        JSON.parse(String(init.body));
      await Bun.sleep(rnd() * 4);
      const write = b.tag === "pause" || b.tag === "resume" || b.tag === "stop";
      if (write && rnd() < bad) {
        log.push(`${me} ${b.tag}${b.paused ?? ""} cut before`);
        throw Error("cut");
      }
      let r: Response;
      const receipt = { session, operation: b.operation };
      if (b.tag === "list") r = R({ tag: "listing", sessions: [S(paused || stopped)] });
      else if (b.tag === "history")
        r = R({
          tag: "record",
          summary: S(paused),
          items: [
            { prompt: "a", text: "a", state: { tag: "waiting", reason: { tag: "queued" } } },
            { prompt: "work", text: "work", state: { tag: "running" } },
          ],
          queue: { prompts: ["a"] },
          pause_mark: mark,
          ...(stopped ? { stopped_queue: { prompts: ["a"] } } : {}),
        });
      else if (b.tag === "close") {
        if (receipts.has(b.operation)) r = R({ tag: "accepted", ...receipt });
        else {
          closed.add(b.operation);
          r = R({ tag: "closed", ...receipt });
        }
      } else if (b.tag === "lookup") r = err("unavailable, inspect history before acting");
      else if (receipts.has(b.operation)) r = receipts.get(b.operation)!.clone();
      else if (closed.has(b.operation)) r = err("operation closed");
      else if (b.tag === "hibernate") r = R({ tag: "stored", ...receipt });
      else {
        const free = b.tag === "resume" || (b.tag === "pause" && !b.paused);
        if (free && b.pause_mark && b.pause_mark !== mark) {
          log.push(`${me} resume STALE`);
          r = err(STALE);
        } else if (free && rnd() < busyP) {
          log.push(`${me} resume busy`);
          r = err(BUSY);
        } else {
          if (b.tag === "stop") {
            stopped = true;
            next();
          } else if (b.tag === "resume") paused = stopped = false;
          else {
            paused = b.paused === true;
            if (paused) next();
          }
          log.push(`${me} ${free ? "FREED" : b.tag === "stop" ? "STOPPED" : "HELD"}`);
          const a = { tag: b.tag === "pause" ? "stored" : "accepted", ...receipt };
          r = R(a);
          if (!free) r.headers.set("matrix-pause-mark", mark);
          receipts.set(b.operation, r.clone());
          if (rnd() < bad) {
            log.push(`${me} answer lost`);
            await Bun.sleep(3);
            throw Error("lost");
          }
        }
      }
      await Bun.sleep(rnd() * 4);
      return r;
    };
  const S = (p: boolean) => ({
    session,
    title: "t",
    created_ms: 1,
    changed_ms: 1,
    last: 3,
    activity: "idle",
    approvals: 0,
    questions: 0,
    queued: 1,
    start: { tag: "ready" },
    provider: "codex",
    paused: p || undefined,
  });
  let journal = new Memory(),
    lock = locks();
  const open = async (me: number) => {
    const c = call(me);
    let line: Matrix;
    const d =
      mode === "plain"
        ? undefined
        : new Delivery(
            "person",
            ledger,
            journal,
            c,
            () => true,
            (t) => errors.push(t),
            lock,
            () => Bun.sleep(3 + rnd() * 6),
          );
    line = new Matrix(new Service((p, i) => (d ? d.call(p, i) : c(p, i))), undefined, 10000, 6);
    if (d) d.resends.session = id => line.sessionProvider(id);
    if (d) line.ledger = () => ledger;
    await line.connect(
      (m) => {
        if (m["type"] === "error") errors.push(String(m["message"]));
      },
      { queue_control: true, session_reload: true },
    );
    await line.changed(session);
    return line;
  };
  const pages = [await open(1)];
  if (mode === "devices") {
    journal = new Memory();
    lock = locks();
  }
  if (mode === "tabs" || mode === "devices") pages.push(await open(2));
  const all: Promise<unknown>[] = [];
  for (const c of presses) {
    const p = pages[Number(c[0]) - 1] ?? pages[0]!;
    log.push("[" + c + "]");
    all.push(
      c[1] === "S"
        ? p.reload(session, "POST", true)
        : p.receive({ type: "set_paused", session_id: session, paused: c[1] === "P" }),
    );
    await Bun.sleep(gap());
  }
  await Promise.all(all);
  await Bun.sleep(12);
  // Deliver the final service change, including a foreign hold still in
  // flight when this browser received a successful Resume.
  await Promise.all(pages.map((p) => p.changed(session)));
  for (const p of pages) p.close();
  const held = paused || stopped,
    want = presses.at(-1)![1] !== "R";
  if (mode === "journal" || mode === "tabs") {
    if (!want && held) {
      expect(
        errors.includes("The session is busy. Press Resume again."),
        log.join(" "),
      ).toBe(true);
      expect(log.filter((s) => s.includes("resume busy")).length).toBeGreaterThanOrEqual(11);
    }
  }
  if (mode === "plain" && bad && want && !held) expect(errors.length).toBeGreaterThan(0);
  const kind =
    held === want
      ? "right"
      : want && mode === "plain" && bad
        ? "unconfirmed hold without journal"
        : want
          ? "HOLD LOST"
          : errors.length
            ? "held after Resume, error shown"
            : "HELD AFTER RESUME, SILENT";
  const k = mode + (bad ? ", cuts" : "") + ": " + kind;
  stats[k] = (stats[k] ?? 0) + 1;
  if (kind !== "right" && (shown[k] = (shown[k] ?? 0) + 1) <= 2)
    console.log(
      k,
      "|",
      stop ? "stop" : "pause",
      log.join(" "),
      "|",
      [...new Set(errors)].join("; ").slice(0, 120),
    );
}
test("quick presses in one page, two tabs and two devices, with cuts and busy replies", async () => {
  const one = ["RP", "RPR", "RPRP", "RR", "RRP", "RRPP", "RPPR", "RPRR", "PR", "PRPR"].map((s) =>
    [...s].map((c) => "1" + c),
  );
  const two = one.map((s) => s.map((c, i) => (i % 2 ? "2" : "1") + c[1]));
  for (const bad of [0, 0.2])
    for (let i = 0; i < 30; i++)
      for (const mode of ["plain", "journal", "tabs", "devices"])
        await Promise.all(
          (mode === "tabs" || mode === "devices" ? two : one).flatMap((s) =>
            [true, false].map((stop) =>
              run(mode, stop, s, i % 3 === 0 ? () => 0 : () => rnd() * 14, bad, i % 2 ? 0.6 : 0.2),
            ),
          ),
        );
  for (const k of Object.keys(stats).sort()) console.log(k, stats[k]);
  for (const k of Object.keys(stats)) {
    expect(k).not.toContain("HOLD LOST");
    expect(k).not.toContain("SILENT");
  }
}, 115000);
