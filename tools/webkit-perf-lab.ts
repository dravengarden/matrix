/** Desktop WebKit interaction lab: the desktop-perf fixture (500 sessions) in
 * the Playwright WebKit pinned by the dev shell, driven by trusted input.
 *
 *   just webkit-perf-lab                                 this checkout
 *   just webkit-perf-lab base=/a/fixture.js new=/b/fixture.js
 *
 * Several bundles alternate for `--rounds`, so a base and a change see the
 * same host. Build the bundle of another checkout there with
 * `node tools/idb-browser-bundle.mjs <dir> desktop-perf`.
 *
 * Per click it reports pointerup to the first commit, to the last synchronous
 * commit (the last one before the first frame), and to the first and second
 * frame, plus the commit count. A separate pass walks the fiber tree to name
 * what started each commit; that walk is slow, so its times are not reported.
 *
 *   --rounds N    alternations of the bundles (default 3)
 *   --clicks N    measured clicks and keys per round (default 20)
 *   --wait MIN    how long each run may wait for a quiet host (default 10)
 *   --out FILE    write the receipt
 *   --allow-noise do not wait for a quiet host; the receipt still says invalid
 */
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { createRequire } from "node:module";
import { loadavg } from "node:os";
import { join } from "node:path";
import { Command } from "./lib/command.ts";
import { summarizeInteractions, type InteractionSample } from "./webkit-perf-lab-report.ts";
import { commitProbeScript } from "./webkit-perf-lab-probe.ts";

const MAX_LOAD = 8;
const MAX_CPU_PRESSURE = 10;
const WARM_ROWS = 5;
const WARMUP = 10;
const ATTRIBUTED = 5;

const args = process.argv.slice(2);
const flag = (name: string): boolean => {
  const at = args.indexOf(name);
  if (at >= 0) args.splice(at, 1);
  return at >= 0;
};
const option = (name: string): string | undefined => {
  const at = args.indexOf(name);
  return at < 0 ? undefined : args.splice(at, 2)[1];
};
const count = (name: string, fallback: number): number => {
  const value = Number(option(name) ?? fallback);
  if (!Number.isInteger(value) || value < 1) throw new Error(`Invalid ${name}`);
  return value;
};
const rounds = count("--rounds", 3);
const clicks = count("--clicks", 20);
const quietWaitMs = count("--wait", 10) * 60_000;
const out = option("--out");
const allowNoise = flag("--allow-noise");

const runner = process.env.MATRIX_VISUAL_PLAYWRIGHT;
if (runner === undefined)
  throw new Error("run inside the dev shell: nix develop -c just webkit-perf-lab");
// The runner ships with the pinned browsers and is not a workspace dependency.
const { webkit } = createRequire(import.meta.url)(`${runner}/@playwright/test`) as {
  webkit: { launch(): Promise<Browser> };
};
interface Page {
  on(event: "pageerror", listener: (error: unknown) => void): void;
  route(url: string, handler: (route: Route) => unknown): Promise<void>;
  goto(url: string): Promise<unknown>;
  evaluate<T>(expression: string): Promise<T>;
  waitForFunction(
    expression: string,
    arg?: unknown,
    options?: { timeout: number },
  ): Promise<unknown>;
  waitForTimeout(ms: number): Promise<void>;
  readonly mouse: {
    move(x: number, y: number): Promise<void>;
    down(): Promise<void>;
    up(): Promise<void>;
    click(x: number, y: number): Promise<void>;
  };
  readonly keyboard: { press(key: string): Promise<void> };
}
interface Route {
  request(): { url(): string };
  fulfill(response: { status?: number; contentType?: string; body: string }): Promise<void>;
}
interface Browser {
  newPage(options: { viewport: { width: number; height: number } }): Promise<Page>;
  close(): Promise<void>;
  version(): string;
}

async function noise() {
  const pressure = await readFile("/proc/pressure/cpu", "utf8").catch(() => "");
  const cpuPressure = Number(/some avg10=([\d.]+)/.exec(pressure)?.[1] ?? Number.NaN);
  const load = loadavg()[0]!;
  return { load, cpuPressure, quiet: load < MAX_LOAD && !(cpuPressure > MAX_CPU_PRESSURE) };
}

async function waitForQuietHost(): Promise<void> {
  const began = Date.now();
  while (!allowNoise && !(await noise()).quiet) {
    if (Date.now() - began > quietWaitMs) {
      console.error("webkit-perf-lab: the host stayed busy; measuring anyway, marked invalid");
      return;
    }
    await Bun.sleep(5_000);
  }
}

async function buildBundle(): Promise<string> {
  const dir = await mkdtemp(join(process.env.TMPDIR ?? "/var/tmp", "webkit-perf-lab-"));
  try {
    const { code } = await new Command("node", {
      args: ["tools/idb-browser-bundle.mjs", dir, "desktop-perf"],
      stdout: "inherit",
      stderr: "inherit",
    }).spawn().status;
    if (code !== 0) throw new Error("fixture bundle failed");
    return await readFile(join(dir, "fixture.js"), "utf8");
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
}

const html = `<!doctype html><meta charset="utf-8"><script>
localStorage.setItem("cowboy:theme-system-default-v1", "1");
localStorage.setItem("cowboy-theme-mode", "light");
globalThis.CowboyDeviceProof = { proof: async () => "fixture", resetChallenge() {}, install() {} };
${commitProbeScript}
</script><script type="module">
try { const m = await import("/fixture.js"); await m.runDesktopPerfFixture(); globalThis.__labReady = "ok"; }
catch (error) { globalThis.__labReady = String(error?.stack ?? error); }
</script>`;

async function openFixture(browser: Browser, bundle: string): Promise<Page> {
  const page = await browser.newPage({ viewport: { width: 1920, height: 1080 } });
  page.on("pageerror", (error) => console.error("pageerror", String(error).slice(0, 300)));
  await page.route("**/*", (route) => {
    const { pathname } = new URL(route.request().url());
    if (pathname === "/fixture.js")
      return route.fulfill({ contentType: "text/javascript", body: bundle });
    if (pathname === "/") return route.fulfill({ contentType: "text/html", body: html });
    return route.fulfill({ status: 404, body: "" });
  });
  await page.goto("https://cowboy-conformance.invalid/?sessions=500&jank=0");
  await page.waitForFunction("globalThis.__labReady", undefined, { timeout: 60_000 });
  const ready = await page.evaluate<string>("globalThis.__labReady");
  if (ready !== "ok") throw new Error(ready);
  await page.waitForTimeout(1_500);
  return page;
}

async function sample(page: Page, act: () => Promise<void>): Promise<InteractionSample> {
  await act();
  await page.waitForFunction("globalThis.__lab.result", undefined, { timeout: 15_000 });
  return await page.evaluate<InteractionSample>("globalThis.__lab.result");
}

/** The first five rows are visited in turn, so their transcripts are in memory. */
async function switches(page: Page, total: number, first = 0): Promise<InteractionSample[]> {
  const rows = await page.evaluate<[number, number][]>(
    `[...document.querySelectorAll("[data-desktop-session-row]")].slice(0, ${WARM_ROWS})
      .map((row) => { const r = row.getBoundingClientRect(); return [r.x + r.width * 0.4, r.y + r.height / 2]; })`,
  );
  const samples: InteractionSample[] = [];
  for (let i = 0; i < total; i++) {
    const [x, y] = rows[(first + i) % rows.length]!;
    await page.mouse.move(x, y);
    await page.waitForTimeout(150);
    await page.evaluate(`globalThis.__lab.arm("pointerup")`);
    samples.push(
      await sample(page, async () => {
        await page.mouse.down();
        await page.waitForTimeout(60);
        await page.mouse.up();
      }),
    );
    await page.waitForTimeout(300);
  }
  return samples;
}

async function typing(page: Page, total: number): Promise<InteractionSample[]> {
  const [x, y] = await page.evaluate<[number, number]>(
    `(() => { const r = [...document.querySelectorAll(".cm-content")].at(-1).getBoundingClientRect(); return [r.x + 20, r.y + r.height / 2]; })()`,
  );
  await page.mouse.click(x, y);
  await page.waitForTimeout(500);
  const samples: InteractionSample[] = [];
  for (let i = 0; i < total; i++) {
    await page.evaluate(`globalThis.__lab.arm("keydown")`);
    samples.push(await sample(page, () => page.keyboard.press("abcdefghij"[i % 10]!)));
  }
  return samples;
}

const bundles: { label: string; code: string }[] = [];
for (const arg of args) {
  const at = arg.indexOf("=");
  if (at < 1) throw new Error(`Expected label=fixture.js, got ${arg}`);
  bundles.push({ label: arg.slice(0, at), code: await readFile(arg.slice(at + 1), "utf8") });
}
if (bundles.length === 0) bundles.push({ label: "checkout", code: await buildBundle() });

const runs = [];
let version = "";
for (let round = 0; round < rounds; round++) {
  for (const { label, code } of bundles) {
    await waitForQuietHost();
    const before = await noise();
    const browser = await webkit.launch();
    version = browser.version();
    try {
      const page = await openFixture(browser, code);
      const click = (await switches(page, WARMUP + clicks)).slice(WARMUP);
      const type = await typing(page, clicks);
      const after = await noise();
      let starts: { click: InteractionSample[]; type: InteractionSample[] } | undefined;
      if (round === 0) {
        await page.evaluate("globalThis.__lab.attribute = true");
        starts = { click: await switches(page, ATTRIBUTED), type: await typing(page, 3) };
      }
      const run = {
        label,
        round,
        valid: before.quiet && after.quiet,
        before,
        after,
        click: summarizeInteractions(click),
        type: summarizeInteractions(type),
        ...(starts && {
          clickStarts: starts.click.map((s) => s.commits),
          typeStarts: starts.type.map((s) => s.commits),
        }),
      };
      runs.push(run);
      const noted = `load ${before.load.toFixed(1)}→${after.load.toFixed(1)} cpu ${before.cpuPressure}→${after.cpuPressure}`;
      console.log(`${label} #${round} ${run.valid ? "valid" : "INVALID (noisy host)"} ${noted}`);
      for (const kind of ["click", "type"] as const) {
        const s = run[kind];
        console.log(
          `  ${kind.padEnd(5)} first commit ${s.firstCommit} | last sync commit ${s.lastSyncCommit} | frame 1 ${s.frame1} | frame 2 ${s.frame2} ms | commits ${s.commits} (${s.syncCommits} before frame 1)`,
        );
      }
      for (const commits of run.clickStarts?.slice(-2) ?? [])
        for (const c of commits)
          console.log(
            `    ${c.beforeFrame ? "sync " : "later"} ${c.at.toFixed(0).padStart(4)} ${c.starts?.join(", ") || "-"}`,
          );
    } finally {
      await browser.close();
    }
  }
}
const receipt = {
  schema: "matrix-webkit-perf-lab/v1",
  webkit: version,
  valid: runs.every((run) => run.valid),
  limits: { load: MAX_LOAD, cpuPressure: MAX_CPU_PRESSURE },
  runs,
};
if (out) await writeFile(out, `${JSON.stringify(receipt, null, 2)}\n`);
if (!receipt.valid) {
  console.error("webkit-perf-lab: a run was noisy; its numbers are not evidence");
  process.exitCode = 1;
}
