/** Profile the Desktop App under a production-sized workload in an already
 * running Chrome (disposable context, fictitious origin, no credentials; see
 * cdp-fixture.ts). Writes unprofiled trial data and budget verdicts to receipt.json.
 * Optional --profile adds a separate hotspot-only pass.
 * PERF_JANK=1 enables long history, 32 busy sessions, split stream controls,
 * trace capture and a separate React count pass. PERF_SESSIONS=1000 enlarges
 * that workload; PERF_SCENARIOS selects a diagnostic subset (not a budget verdict).
 * Use a dedicated disposable Chrome for tracing, which is browser-wide.
 *
 * Usage: bun tools/desktop-perf-profile.ts <endpoint> <out-dir> [perf-data.json] [--trials N] [--profile]
 */
import { mkdir, readFile, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { Command } from "./lib/command.ts";
import { openFixturePage } from "./cdp-fixture.ts";
import { reactHookScript } from "./desktop-perf-react-hook.ts";

const args = process.argv.slice(2);
const trialsIndex = args.indexOf("--trials");
const trials = trialsIndex < 0 ? 5 : Number(args.splice(trialsIndex, 2)[1]);
if (!Number.isInteger(trials) || trials < 1) throw new Error("Invalid --trials");
const profilePass = args.includes("--profile");
const jank = process.env.PERF_JANK === "1";
const sessionCount = jank && process.env.PERF_SESSIONS === "1000" ? 1000 : 500;
const [endpoint = "http://127.0.0.1:9222", out = "/tmp/cowboy-desktop-perf", data] = args.filter(
  (arg) => !arg.startsWith("--"),
);
const only = process.env.PERF_SCENARIOS?.split(",");
await mkdir(out, { recursive: true });
const files: Record<string, { type: string; body: Uint8Array }> = {};
if (data) {
  files["/perf-data.json"] = {
    type: "application/json",
    body: await readFile(data),
  };
}

// Count actual CM6 DOM lifetimes during diagnostic boot only. A view can
// already be detached by the time the mutation observer runs.
const countColdEditors = `
const editors = new Set();
const observer = new MutationObserver(records => {
  for (const record of records) for (const node of record.addedNodes) {
    if (!(node instanceof Element)) continue;
    if (node.matches(".cm-editor")) editors.add(node);
    for (const editor of node.querySelectorAll(".cm-editor")) editors.add(editor);
  }
});
observer.observe(document, {childList: true, subtree: true});
globalThis.finishColdEditors = () => {
  observer.disconnect();
  const total = editors.size;
  const discardedDisabled = [...editors].filter(editor => !editor.isConnected &&
    editor.querySelector('.cm-content[contenteditable="false"]')).length;
  editors.clear();
  return {total, discardedDisabled};
};
`;

const page = await openFixturePage(
  endpoint,
  "desktop-perf",
  (token) =>
    `<!doctype html><script>
history.replaceState(null, "", location.pathname + "?sessions=${sessionCount}&jank=${jank ? 1 : 0}");
localStorage.setItem("cowboy:theme-system-default-v1", "1");
localStorage.setItem("cowboy-theme-mode", ${JSON.stringify(process.env.PERF_THEME ?? "light")});
${jank ? reactHookScript + countColdEditors : ""};
globalThis.CowboyDeviceProof = { proof: async () => "fixture", resetChallenge() {}, install() {} };
</script><script type="module">
let result;
try { const { runDesktopPerfFixture } = await import("/fixture.js"); result = { ok: true, tests: await runDesktopPerfFixture() }; }
catch (error) { result = { ok: false, error: String(error && error.stack || error) }; }
await fetch("/report/${token}", { method: "POST", body: JSON.stringify(result) });
</script>`,
  files,
);

interface ProfileNode {
  id: number;
  callFrame: { functionName: string; url: string; lineNumber: number };
  hitCount?: number;
}
function hottest(
  profile: { nodes: ProfileNode[]; samples: number[]; timeDeltas: number[] },
  top = 25,
) {
  const self = new Map<number, number>();
  profile.samples.forEach((id, index) =>
    self.set(id, (self.get(id) ?? 0) + (profile.timeDeltas[index] ?? 0)),
  );
  const byFrame = new Map<string, number>();
  let total = 0;
  for (const node of profile.nodes) {
    const micros = self.get(node.id) ?? 0;
    total += micros;
    const frame = node.callFrame;
    const key = `${frame.functionName || "(anonymous)"} ${frame.url
      .split("/")
      .pop()}:${frame.lineNumber + 1}`;
    byFrame.set(key, (byFrame.get(key) ?? 0) + micros);
  }
  return [...byFrame]
    .sort((a, b) => b[1] - a[1])
    .slice(0, top)
    .map(
      ([key, micros]) =>
        `${(micros / 1000).toFixed(1).padStart(8)}ms ${((100 * micros) / total)
          .toFixed(1)
          .padStart(5)}%  ${key}`,
    );
}

const scenarios: Record<string, string> = {
  idle: "cowboyPerf.measure(() => new Promise(r => setTimeout(r, 3000)))",
  churn: "cowboyPerf.measure(() => cowboyPerf.churn(5000, 250))",
  stream: "cowboyPerf.measure(() => cowboyPerf.stream(8000))",
  switch: "cowboyPerf.measure(() => cowboyPerf.switchCohorts())",
  "new-from": "cowboyPerf.measure(() => cowboyPerf.openNewFrom(3))",
  "restore-deadlock": "cowboyPerf.measure(() => cowboyPerf.restoreDeadlock())",
  type: "",
  "sidebar-nav": "",
  "sidebar-menu": "",
  "sidebar-drag": "",
  ...(jank
    ? {
        "active-only":
          'cowboyPerf.measure(() => cowboyPerf.stream(5000,{scope:"active",chunkMs:60}))',
        "background-only":
          'cowboyPerf.measure(() => cowboyPerf.stream(5000,{scope:"background",chunkMs:60}))',
        mixed:
          'cowboyPerf.measure(() => cowboyPerf.stream(5000,{scope:"mixed",chunkMs:60,churnMs:250}))',
        "type-idle": "",
      }
    : {}),
};
async function noise() {
  const loadavg = Number((await readFile("/proc/loadavg", "utf8")).split(" ")[0]);
  const psi = Number(/some avg10=([\d.]+)/.exec(await readFile("/proc/pressure/cpu", "utf8"))?.[1]);
  return { loadavg1m: loadavg, cpu_psi_some_avg10: psi };
}
function noisy(n: Awaited<ReturnType<typeof noise>>) {
  return (
    !Number.isFinite(n.loadavg1m) ||
    !Number.isFinite(n.cpu_psi_some_avg10) ||
    n.loadavg1m >= 4 ||
    n.cpu_psi_some_avg10 > 5
  );
}
const sleep = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));
async function key(key: string, code: string, modifiers = 0, text?: string) {
  await page.send("Input.dispatchKeyEvent", {
    type: "keyDown",
    key,
    code,
    modifiers,
    ...(text && { text }),
  });
  await page.send("Input.dispatchKeyEvent", { type: "keyUp", key, code, modifiers });
}
async function interactive(name: string) {
  const row = "[data-desktop-session-row]";
  if (name === "type" || name === "type-idle") {
    await page.evaluate(
      `(() => {const editor=document.querySelector("[data-desktop-region='prompt.composer'] [contenteditable='true'], [data-desktop-region='prompt.composer'] textarea") ?? document.querySelector("[contenteditable='true'], textarea"); if(!editor)throw Error("missing Prompt editor"); editor.focus(); if(document.activeElement!==editor)throw Error("Prompt editor not focused"); return true})()`,
    );
    await key("a", "KeyA", 2);
    await key("Backspace", "Backspace");
    await page.send("Input.insertText", {
      text: "## Long prompt\n" + "- check the module\n".repeat(120),
    });
    await sleep(300);
    if (jank) await page.evaluate("__reactCounts.reset(); true");
    await page.evaluate(
      `globalThis.__perfEvents=[]; globalThis.__dispatchDelays=[]; globalThis.__paintDelays=[]; globalThis.__keyCapture=e=>{__dispatchDelays.push(Math.max(0,performance.now()-e.timeStamp)); requestAnimationFrame(()=>requestAnimationFrame(()=>__paintDelays.push(performance.now()-e.timeStamp)));}; window.addEventListener("keydown",__keyCapture,true); globalThis.__perfObserver=new PerformanceObserver(list => { for(const e of list.getEntries()) if(e.name==="keydown") __perfEvents.push({duration:e.duration, delay:e.processingStart-e.startTime}); }); __perfObserver.observe({type:"event",durationThreshold:16}); true`,
    );
    await page.evaluate(
      name === "type-idle"
        ? "(globalThis.__trial=cowboyPerf.measure(()=>new Promise(r=>globalThis.__finish=r)),true)"
        : `(globalThis.__trial=cowboyPerf.measure(async()=>{let resolve;globalThis.__finish=()=>resolve();await Promise.all([cowboyPerf.stream(${jank ? 6000 : 4000},{chunkMs:60,churnMs:${jank ? 250 : 1000}}),new Promise(r=>resolve=r)])}),true)`,
    );
    const inputBefore = await page.evaluate<string>("document.activeElement?.textContent ?? ''");
    const typed = "Please explain the failing test and the scope of the variable.";
    for (const character of typed) {
      await key(character, "", 0, character);
      await sleep(35);
    }
    await sleep(100);
    await page.evaluate("__finish(); true");
    const measured = await page.evaluate<any>("__trial");
    const events = await page.evaluate<any[]>("__perfObserver.disconnect(); __perfEvents");
    const dispatchDelays = await page.evaluate<number[]>(
      "window.removeEventListener('keydown',__keyCapture,true); __dispatchDelays",
    );
    if (dispatchDelays.length !== typed.length) throw new Error("typing keydown count mismatch");
    const paintDelays = await page.evaluate<number[]>("__paintDelays");
    const inputAfter = await page.evaluate<string>("document.activeElement?.textContent ?? ''");
    if (jank && inputAfter === inputBefore) throw new Error("composer text did not change");
    return { ...measured, result: { keys: typed.length, events, dispatchDelays, paintDelays } };
  }
  await page.evaluate(
    `(() => {const list=document.querySelector("[data-desktop-region='sessions.list']"); if(!list?.getClientRects().length) (Array.from(document.querySelectorAll('button[aria-label^="Expand Sessions"], [data-ui-sidebar-toggle]')).find(e=>e.getClientRects().length))?.click(); return true})()`,
  );
  await sleep(200);
  await page.evaluate(
    `(() => {const row=document.querySelector('[data-desktop-session-row]'); if(!row || !row.getClientRects().length)throw Error("sidebar not visible"); row.scrollIntoView({block:"start"}); row.focus(); return true})()`,
  );
  await sleep(150);
  await page.evaluate(
    "(globalThis.__finish=null,globalThis.__trial=cowboyPerf.measure(()=>new Promise(r=>globalThis.__finish=r)),true)",
  );
  const timings: number[] = [];
  if (name === "sidebar-nav") {
    const keys = [
      ["j", "KeyJ", 0],
      ["k", "KeyK", 0],
      ["d", "KeyD", 2],
      ["G", "KeyG", 8],
      ["g", "KeyG", 0],
      ["g", "KeyG", 0],
    ] as const;
    for (let i = 0; i < 30; i++) {
      await page.evaluate(
        `(globalThis.__keyFrame=new Promise((resolve,reject)=>{const timer=setTimeout(()=>reject(Error("navigation key frame was not observed")),2000);window.addEventListener("keydown", e=>requestAnimationFrame(t=>{clearTimeout(timer);resolve(Math.max(0,t-e.timeStamp))}),{once:true,capture:true})}),true)`,
      );
      await key(...keys[i % keys.length]!);
      timings.push(await page.evaluate<number>("__keyFrame"));
    }
  } else if (name === "sidebar-menu") {
    for (let i = 0; i < 5; i++) {
      await page.evaluate(
        `document.querySelector('${i % 2 ? "[data-desktop-folder-row]" : row}')?.focus(); true`,
      );
      await sleep(100);
      await page.evaluate(
        `(() => {globalThis.__menuStart=performance.now(); const row=document.querySelector('${i % 2 ? "[data-desktop-folder-row]" : row}'); if(!row)throw Error("missing row"); row.dispatchEvent(new CustomEvent("cowboy:desktop-session-settings",{bubbles:true,cancelable:true})); return true})()`,
      );
      timings.push(
        await page.evaluate<number>(
          `new Promise((resolve,reject)=>{const start=performance.now();function tick(){if(document.querySelector("[data-desktop-session-menu], [data-desktop-folder-actions]")) resolve(performance.now()-__menuStart);else if(performance.now()-start>2000) reject(Error("menu did not open"));else requestAnimationFrame(tick)}tick()})`,
        ),
      );
      await key("Escape", "Escape");
      await sleep(100);
    }
  } else {
    await key("o", "KeyO");
    await sleep(100);
    const points = await page.evaluate<{ x: number; y: number }[]>(
      `Array.from(document.querySelectorAll('${row}')).slice(0,16).map((row,i)=>{const r=(i===0?row.querySelector(".cowboy-session-grip")??row:row).getBoundingClientRect();return {x:r.left+r.width/2,y:r.top+r.height/2}})`,
    );
    if (points.length !== 16) throw new Error("missing drag rows");
    const grip = await page.evaluate(
      `document.elementFromPoint(${points[0]!.x},${points[0]!.y})?.closest(".cowboy-session-grip")?.outerHTML.slice(0,100) ?? null`,
    );
    if (!grip) throw new Error("drag start does not hit grip: " + JSON.stringify(points[0]));
    await page.send("Input.dispatchMouseEvent", {
      type: "mousePressed",
      button: "left",
      buttons: 1,
      clickCount: 1,
      ...points[0],
    });
    await sleep(100);
    for (const point of points.slice(1)) {
      await page.send("Input.dispatchMouseEvent", {
        type: "mouseMoved",
        button: "left",
        buttons: 1,
        ...point,
      });
      await sleep(30);
    }
    if (!(await page.evaluate<boolean>('!!document.querySelector("[data-dragging-row=true]")'))) {
      await page.send("Input.dispatchMouseEvent", {
        type: "mouseReleased",
        button: "left",
        buttons: 0,
        ...points.at(-1),
      });
      throw new Error("drag never picked up a row");
    }
    await page.send("Input.dispatchMouseEvent", {
      type: "mouseReleased",
      button: "left",
      buttons: 0,
      ...points.at(-1),
    });
    await key("Escape", "Escape");
  }
  await page.evaluate(`__finish(${JSON.stringify(timings)}); true`);
  return page.evaluate<any>("__trial");
}
async function scenarioRun(name: string, trial = 0) {
  if (name === "switch") {
    await page.evaluate("cowboyPerf.warmSwitches()");
    return page.evaluate<any>(`cowboyPerf.measure(() => cowboyPerf.switchCohorts(${trial}))`);
  }
  if (name === "restore-deadlock")
    return page.evaluate<any>(`cowboyPerf.measure(() => cowboyPerf.restoreDeadlock(${trial}))`);
  const expression = scenarios[name];
  return expression ? page.evaluate<any>(expression) : interactive(name);
}
async function run(name: string, trial = 0) {
  const metrics = async () =>
    Object.fromEntries(
      (await page.send("Performance.getMetrics")).metrics.map(
        (m: { name: string; value: number }) => [m.name, m.value],
      ),
    ) as Record<string, number>;
  const before = await metrics();
  const measured = await scenarioRun(name, trial);
  const after = await metrics();
  return {
    ...measured,
    cdp: {
      before,
      after,
      delta: Object.fromEntries(
        Object.keys(after).map((name) => [name, after[name]! - (before[name] ?? 0)]),
      ),
    },
  };
}
function percentile(values: number[], p: number) {
  return values.length
    ? [...values].sort((a, b) => a - b)[Math.max(0, Math.ceil(values.length * p) - 1)]
    : null;
}
function summarize(name: string, raw: any[]) {
  for (const r of raw) {
    if (r.error) continue;
    if (name === "switch") {
      const warm = r.result.filter((s: any) => ["memory", "replica"].includes(s.source));
      const network = r.result.filter((s: any) => s.source === "network");
      for (const [prefix, samples] of [
        ["warm", warm],
        ["network", network],
      ] as const) {
        r[prefix + "Shell"] = percentile(
          samples.map((s: any) => s.shell).filter(Number.isFinite),
          0.5,
        );
        r[prefix + "FirstScreen"] = percentile(
          samples.map((s: any) => s.first_screen).filter(Number.isFinite),
          0.5,
        );
      }
    }
    if (name === "new-from") {
      r.openMs = percentile(
        r.result.map((s: any) => Math.max(0, s.openMs - 30)),
        0.5,
      );
      r.menuMs = percentile(
        r.result.map((s: any) => s.menuMs),
        0.5,
      );
    }
    if (name === "type" || name === "type-idle") {
      r.slowFraction = r.result.events.filter((e: any) => e.duration >= 50).length / r.result.keys;
      r.dispatchDelay = percentile(r.result.dispatchDelays, 0.5);
      r.paintP95 = percentile(r.result.paintDelays, 0.95);
    }
    if (name === "sidebar-nav" || name === "sidebar-menu") {
      r.actionMedian = percentile(r.result, 0.5);
      r.actionP95 = percentile(r.result, 0.95);
    }
    if (name === "restore-deadlock") {
      r.restoreMs = r.result.maskClearMs;
      r.restoreDriftPx = r.result.driftPx;
    }
  }
  const metrics = [
    "longTasks",
    "p95FrameMs",
    "missedVsyncs",
    "durationMs",
    "warmShell",
    "warmFirstScreen",
    "networkShell",
    "networkFirstScreen",
    "openMs",
    "menuMs",
    "slowFraction",
    "dispatchDelay",
    "paintP95",
    "actionMedian",
    "actionP95",
    "restoreMs",
    "restoreDriftPx",
  ];
  return Object.fromEntries(
    metrics.map((metric) => {
      const values = raw.map((r) => r[metric]).filter(Number.isFinite);
      return [metric, { median: percentile(values, 0.5), p95: percentile(values, 0.95) }];
    }),
  );
}
async function runProfilePass() {
  await page.send("Profiler.enable");
  const attribution = [];
  await page.send("Profiler.setSamplingInterval", { interval: 250 });
  for (const name of Object.keys(scenarios) as (keyof typeof scenarios)[]) {
    if (only && !only.includes(name)) continue;
    const pre = await noise();
    const trace: unknown[] = [];
    let complete!: () => void;
    const ended = new Promise<void>((resolve) => {
      complete = resolve;
    });
    const unsubscribe = page.onEvent((method, params) => {
      if (method === "Tracing.dataCollected") trace.push(...params.value);
      if (method === "Tracing.tracingComplete") complete();
    });
    if (jank)
      await page.send("Tracing.start", {
        categories:
          "devtools.timeline,v8,disabled-by-default-devtools.timeline.stack,disabled-by-default-devtools.timeline",
        transferMode: "ReportEvents",
      });
    await page.send("Profiler.start");
    try {
      const result = await run(name);
      const post = await noise();
      attribution.push({ name, pre, post, validHost: !noisy(pre) && !noisy(post), result });
    } finally {
      const { profile } = await page.send("Profiler.stop");
      await writeFile(join(out, `${name}.cpuprofile`), JSON.stringify(profile));
      console.log(name, hottest(profile));
      if (jank) {
        await page.send("Tracing.end");
        await ended;
        await writeFile(join(out, `${name}.trace.json`), JSON.stringify(trace));
      }
      unsubscribe();
    }
  }
  await writeFile(join(out, "attribution.json"), JSON.stringify(attribution, null, 2));
  if (jank) {
    const renders = [];
    for (const name of Object.keys(scenarios)) {
      if (only && !only.includes(name)) continue;
      const pre = await noise();
      // Warm the hook's previous-tree snapshot with a short independent run.
      await page.evaluate("__reactCounts.start(); true");
      await page.evaluate("cowboyPerf.churn(250,100)");
      await page.evaluate("__reactCounts.start(); true");
      const result = await run(name);
      const counts = await page.evaluate("__reactCounts.stop()");
      const post = await noise();
      renders.push({ name, pre, post, validHost: !noisy(pre) && !noisy(post), result, counts });
    }
    await writeFile(join(out, "renders.json"), JSON.stringify(renders, null, 2));
  }
}

async function main() {
  await page.send("Performance.enable");
  await page.send("Emulation.setDeviceMetricsOverride", {
    width: 1920,
    height: 1080,
    deviceScaleFactor: 1,
    mobile: false,
  });
  const mounted = await page.report;
  await sleep(500);
  if (mounted?.ok !== true) throw new Error(JSON.stringify(mounted));
  const distribution = await page.evaluate(
    "({sessions:cowboyPerf.sessions.length,rows:document.querySelectorAll('[data-desktop-session-row]').length,folders:document.querySelectorAll('[data-desktop-folder-row]').length,opened:document.querySelector('[data-desktop-transcript-scroller][data-transcript-session]')?.dataset.transcriptSession, busy:cowboyPerf.sessions.filter(s=>s.status==='busy').length})",
  );
  console.log("fixture", JSON.stringify(distribution));
  if (jank) {
    const cold = await page.evaluate<{ total: number; discardedDisabled: number }>(
      "finishColdEditors()",
    );
    console.log("cold editors", JSON.stringify(cold));
    await writeFile(join(out, "cold-editors.json"), JSON.stringify(cold));
    if (!data && (cold.total === 0 || cold.discardedDisabled > 0))
      throw new Error("Expected a mounted prompt without a discarded disabled CM6 view");
  }
  const results = [];
  const host_noise = [];
  let invalid =
    trials < 5 ||
    jank ||
    Boolean(only) ||
    distribution.sessions !== 500 ||
    distribution.rows !== 500 ||
    distribution.folders !== 3;
  for (const name of Object.keys(scenarios) as (keyof typeof scenarios)[]) {
    if (only && !only.includes(name)) continue;
    const raw = [];
    for (let i = 0; i < trials; i++) {
      console.log("trial", name, i + 1);
      const pre = await noise();
      try {
        raw.push(await run(name, i));
      } catch (error) {
        raw.push({ error: String(error) });
        invalid = true;
        await page.evaluate("globalThis.__finish?.([]); true").catch(() => {});
      }
      const post = await noise();
      const validHost = !noisy(pre) && !noisy(post);
      host_noise.push({ scenario: name, trial: i + 1, pre, post, validHost });
      if (!validHost) invalid = true;
    }
    const summary = summarize(name, raw);
    if (
      name === "switch" &&
      [
        summary.warmShell,
        summary.warmFirstScreen,
        summary.networkShell,
        summary.networkFirstScreen,
      ].some((m) => m.median === null)
    )
      invalid = true;
    results.push({ name, raw, summary });
  }
  const thresholds = await readFile("contracts/frontend-performance-budgets.json", "utf8")
    .then(JSON.parse)
    .catch((error) => {
      if (error.code === "ENOENT") return {};
      throw error;
    });
  const verdicts: Record<string, string> = {};
  const judge = (id: number, names: string[], metric: string, target: number, hard: number) => {
    const values = results
      .filter((r) => names.includes(r.name))
      .map((r) => r.summary[metric]?.median);
    const value = values.some((v) => v == null) || !values.length ? null : Math.max(...values);
    const limits = (thresholds.lab ?? thresholds)[`PERF-LAB-${String(id).padStart(2, "0")}`] ?? {};
    const key = `PERF-LAB-${String(id).padStart(2, "0")}`;
    const next =
      value === null
        ? "invalid"
        : value > (limits[metric]?.hard ?? hard)
          ? "fail"
          : value > (limits[metric]?.target ?? target)
            ? "warn"
            : "pass";
    const rank = ["pass", "warn", "fail", "invalid"];
    if (rank.indexOf(next) > rank.indexOf(verdicts[key] ?? "")) verdicts[key] = next;
  };
  judge(1, ["idle", "churn", "stream", "type"], "p95FrameMs", 16.8, 33.4);
  judge(7, ["sidebar-drag"], "p95FrameMs", 16.8, 33.4);
  judge(1, ["idle", "churn", "stream", "type"], "longTasks", 0, 1);
  judge(2, ["switch"], "warmShell", 33, 150);
  judge(2, ["switch"], "warmFirstScreen", 75, 150);
  judge(3, ["new-from"], "openMs", 200, 400);
  judge(3, ["new-from"], "menuMs", 33, 80);
  judge(4, ["type"], "slowFraction", 0, 0.009999);
  judge(4, ["type"], "dispatchDelay", 16, 50);
  judge(5, ["sidebar-nav"], "actionMedian", 16, 33);
  judge(5, ["sidebar-nav"], "actionP95", 25, 33);
  judge(5, ["sidebar-nav"], "longTasks", 0, 0);
  judge(6, ["sidebar-menu"], "actionMedian", 33, 80);
  judge(6, ["sidebar-menu"], "longTasks", 0, 1);
  judge(8, ["restore-deadlock"], "restoreMs", 800, 1500);
  // These separate fixture/device budgets are not measured by this workload.
  verdicts["PERF-LAB-09"] = "invalid";
  verdicts["PERF-LAB-10"] = "invalid";
  const verdict =
    invalid ||
    Object.entries(verdicts).some(
      ([id, v]) => !["PERF-LAB-09", "PERF-LAB-10"].includes(id) && v === "invalid",
    )
      ? "invalid"
      : Object.values(verdicts).includes("fail")
        ? "fail"
        : Object.values(verdicts).includes("warn")
          ? "warn"
          : "pass";
  const receipt = {
    schema: "cowboy.desktop-perf-budget/v1",
    revision_sha: new TextDecoder()
      .decode((await new Command("git", { args: ["rev-parse", "HEAD"] }).output()).stdout)
      .trim(),
    sessions: sessionCount,
    workload: jank ? "jank-diagnostic" : "reference",
    fixture_distribution: distribution,
    viewport: { width: 1920, height: 1080, deviceScaleFactor: 1 },
    bundle_sha256: page.digest,
    browser: page.browser,
    trials_per_scenario: trials,
    verdict,
    host_noise,
    scenarios: results,
    verdicts: invalid
      ? Object.fromEntries(Object.keys(verdicts).map((id) => [id, "invalid"]))
      : verdicts,
    provisional_verdicts: verdicts,
    unmeasured_contracts: ["PERF-LAB-09", "PERF-LAB-10"],
  };
  await writeFile(join(out, "receipt.json"), JSON.stringify(receipt, null, 2));
  console.log("receipt", receipt.verdict, join(out, "receipt.json"));
  if (profilePass) await runProfilePass();
}
try {
  await main();
} finally {
  await page.close();
}
