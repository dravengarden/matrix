/** The same page in Chrome and in WebKit on one Mac: text width, line height,
 * row height and the amount of ink of every label. Chrome has to look like the
 * Matrix app for Mac (WebKit), see web/src/macFonts.ts. Needs a Chrome that was
 * started with --force-device-scale-factor=2: emulation does not change the
 * size that Chrome asks the system fonts for. tools/mac-fonts-check builds the
 * page and runs this on a Mac sandbox.
 *
 * Usage: bun tools/mac-fonts-acceptance.ts http://127.0.0.1:PORT <out-dir>
 */
import { mkdir, readFile, rm, writeFile } from "node:fs/promises";
import { existsSync, statSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { Command } from "./lib/command.ts";

const endpoint = process.argv[2] ?? "";
const out = process.argv[3] ?? "";
if (!out.startsWith("/")) throw new Error("expected an absolute output directory");
const root = fileURLToPath(new URL("..", import.meta.url));

/** The display scale at which the difference was reported. */
const START = `Reflect.deleteProperty(Navigator.prototype, "serviceWorker");
localStorage.setItem("matrix:font-scale-display-v1", "0.75");`;
/** Chrome without our rules: the state before them, which has to fail. */
const WITHOUT = `Reflect.deleteProperty(Navigator.prototype, "userAgentData");`;

// Every visible label of the two system stacks. Some titles become Chinese.
const MEASURE = `async () => {
  await document.fonts.ready;
  const leaves = () => [...document.querySelectorAll("#root *")].filter((e) =>
    e.childNodes.length === 1 && e.firstChild.nodeType === 3 && e.textContent.trim().length > 2);
  const seen = {};
  for (const e of leaves()) {
    const { fontWeight, fontFamily } = getComputedStyle(e);
    if (!fontFamily.startsWith("system-ui")) continue;
    seen[fontWeight] = (seen[fontWeight] ?? 0) + 1;
    if (seen[fontWeight] <= 3) e.firstChild.data = ["视频播放", "搬 claude", "你好 test"][seen[fontWeight] - 1];
  }
  await new Promise((done) => setTimeout(done, 400));
  return leaves().flatMap((e, index) => {
    const style = getComputedStyle(e), range = document.createRange();
    range.selectNodeContents(e);
    const box = range.getBoundingClientRect(), own = e.getBoundingClientRect();
    const mono = style.fontFamily.startsWith("ui-monospace");
    if (!mono && !style.fontFamily.startsWith("system-ui")) return [];
    const hit = document.elementFromPoint(box.left + box.width / 2, box.top + box.height / 2);
    if (box.width < 4 || !hit || !(e.contains(hit) || hit.contains(e)) || box.left < own.left - 1 || box.right > own.right + 1) return [];
    if (own.left < 0 || own.right > innerWidth || own.bottom > innerHeight) return [];
    return [{ key: index + " " + e.textContent, mono, han: /\\p{Script=Han}/u.test(e.textContent), weight: style.fontWeight,
      color: style.color, width: box.width, left: own.left, top: own.top, boxWidth: own.width, boxHeight: own.height,
      row: e.closest("[data-desktop-item],[data-session-id]")?.getBoundingClientRect().height ?? 0 }];
  });
}`;

interface Label {
  key: string;
  mono: boolean;
  han: boolean;
  weight: string;
  color: string;
  width: number;
  left: number;
  top: number;
  boxWidth: number;
  boxHeight: number;
  row: number;
}
const SHOTS = [
  ["desktop", 1280, 900],
  ["phone", 390, 800],
].flatMap(([name, width, height]) =>
  [false, true].map((dark) => ({
    name: `${String(name)}-${dark ? "dark" : "light"}`,
    width: Number(width),
    height: Number(height),
    dark,
  })),
);

async function command(name: string, args: string[]): Promise<void> {
  const { code } = await new Command(name, {
    args,
    cwd: root,
    stdout: name === "sips" ? "null" : "inherit",
    stderr: "inherit",
  }).spawn().status;
  if (code !== 0) throw new Error(`${name} failed`);
}

/** How dark each label is, as the area its full colour would cover. */
async function ink(png: string, width: number, labels: Label[]): Promise<number[]> {
  const bitmap = png.replace(/png$/, "bmp");
  await command("sips", ["-s", "format", "bmp", png, "--out", bitmap]);
  const data = await readFile(bitmap);
  await rm(bitmap);
  const start = data.readUInt32LE(10),
    columns = data.readInt32LE(18),
    lines = data.readInt32LE(22),
    depth = data.readUInt16LE(28) / 8;
  const stride = Math.ceil((columns * depth) / 4) * 4,
    scale = columns / width;
  const light = (x: number, y: number): number => {
    const at = start + (lines > 0 ? lines - 1 - y : y) * stride + x * depth;
    return 0.114 * (data[at] ?? 0) + 0.587 * (data[at + 1] ?? 0) + 0.299 * (data[at + 2] ?? 0);
  };
  return labels.map((label) => {
    const values: number[] = [];
    for (
      let y = Math.round((label.top - 1) * scale);
      y < (label.top + label.boxHeight + 1) * scale;
      y++
    ) {
      for (
        let x = Math.round((label.left - 1) * scale);
        x < (label.left + label.width + 1) * scale;
        x++
      )
        values.push(light(x, y));
    }
    const ground =
      values.toSorted((a, b) => a - b)[label.color === "" ? 0 : Math.floor(values.length / 2)] ?? 0;
    const far = Math.max(...values.map((value) => Math.abs(value - ground)));
    return values.reduce((sum, value) => sum + Math.abs(value - ground), 0) / far / scale ** 2;
  });
}

const dist = join(root, "web/mac-fonts-page");
if (!existsSync(join(dist, "index.html")))
  throw new Error("no page: start this with tools/mac-fonts-check");
await mkdir(out, { recursive: true });
const server = Bun.serve({
  hostname: "127.0.0.1",
  port: 0,
  fetch(request) {
    const path = new URL(request.url).pathname,
      file = join(dist, path === "/" ? "index.html" : path);
    return existsSync(file) && statSync(file).isFile()
      ? new Response(Bun.file(file))
      : Response.json({});
  },
});
const url = `http://127.0.0.1:${String(server.port)}/`;

async function chrome(shot: (typeof SHOTS)[number], name: string, start: string): Promise<Label[]> {
  const target = (await (
    await fetch(`${endpoint}/json/new?about:blank`, { method: "PUT" })
  ).json()) as { id: string; webSocketDebuggerUrl: string };
  const socket = new WebSocket(target.webSocketDebuggerUrl);
  await new Promise((open) => {
    socket.onopen = open;
  });
  let last = 0;
  const open = new Map<number, (value: Record<string, never>) => void>();
  socket.onmessage = (event) => {
    const message = JSON.parse(String(event.data)) as {
      id?: number;
      result?: Record<string, never>;
      error?: unknown;
    };
    if (message.error) throw new Error(JSON.stringify(message.error));
    open.get(message.id ?? 0)?.(message.result ?? {});
  };
  const send = (method: string, params: object = {}): Promise<Record<string, never>> =>
    new Promise((done) => {
      open.set(++last, done);
      socket.send(JSON.stringify({ id: last, method, params }));
    });
  await send("Page.enable");
  // Scale 0 keeps the scale of this Chrome.
  await send("Emulation.setDeviceMetricsOverride", {
    width: shot.width,
    height: shot.height,
    deviceScaleFactor: 0,
    mobile: false,
  });
  await send("Emulation.setEmulatedMedia", {
    features: [{ name: "prefers-color-scheme", value: shot.dark ? "dark" : "light" }],
  });
  await send("Page.addScriptToEvaluateOnNewDocument", { source: start });
  await send("Page.navigate", { url });
  await Bun.sleep(8000);
  const answer = (await send("Runtime.evaluate", {
    expression: `(${MEASURE})().then((labels) => JSON.stringify({ scale: devicePixelRatio, labels }))`,
    awaitPromise: true,
    returnByValue: true,
  })) as { result?: { value?: string } };
  const page = JSON.parse(answer.result?.value ?? "{}") as { scale: number; labels: Label[] };
  if (page.scale !== 2) throw new Error(`device scale ${String(page.scale)}`);
  const picture = (await send("Page.captureScreenshot")) as { data?: string };
  await writeFile(join(out, `${name}.png`), Buffer.from(picture.data ?? "", "base64"));
  await writeFile(join(out, `${name}.json`), JSON.stringify(page.labels));
  await send("Page.close");
  return page.labels;
}

const plan = join(out, "fonts-plan.json");
await writeFile(plan, JSON.stringify({ url, out, start: START, measure: MEASURE, shots: SHOTS }));
await command("swift", ["tools/mac-fonts-webkit.swift", plan]);

const between = (values: number[]): number =>
  values.reduce((sum, value) => sum + value, 0) / values.length;
let failures = 0;
for (const shot of SHOTS) {
  const wanted = JSON.parse(
    await readFile(join(out, `webkit-${shot.name}.json`), "utf8"),
  ) as Label[];
  const wantedInk = await ink(join(out, `webkit-${shot.name}.png`), shot.width, wanted);
  for (const before of [true, false]) {
    const name = `chrome-${shot.name}${before ? "-before" : ""}`;
    const got = await chrome(shot, name, before ? START + WITHOUT : START);
    const gotInk = await ink(join(out, `${name}.png`), shot.width, got);
    const pairs = wanted.flatMap((label, index) => {
      const at = got.findIndex(({ key }) => key === label.key),
        other = got[at];
      return other
        ? [
            {
              ...label,
              wide: other.width / label.width,
              rows: other.row - label.row,
              dark: (gotInk[at] ?? 0) / (wantedInk[index] ?? 1),
            },
          ]
        : [];
    });
    const problems = [];
    for (const [group, of] of Object.entries(
      Object.groupBy(
        pairs,
        (label) => `${label.han ? "Chinese" : label.mono ? "mono" : "Latin"} ${label.weight}`,
      ),
    )) {
      const wide = between(of?.map((label) => label.wide) ?? []),
        dark = between(of?.map((label) => label.dark) ?? []);
      const rows = Math.max(...(of?.map((label) => Math.abs(label.rows)) ?? []));
      // PingFang comes in versions: the one of a clean Mac sets its heavier faces 2 % wider.
      // A phone row that holds Chinese is 0.88 px apart with and without our rules:
      // the engines round an unset line height differently.
      const good =
        Math.abs(wide - 1) < (group.startsWith("Chinese") ? 0.025 : 0.01) &&
        Math.abs(dark - 1) < 0.15 &&
        rows < (group.startsWith("Chinese") ? 1 : 0.1);
      if (!good) problems.push(group);
      console.log(
        `${name.padEnd(30)} ${group.padEnd(12)} ${String(of?.length).padStart(3)} labels  width ${wide.toFixed(3)}  ink ${dark.toFixed(2)}  row ${rows.toFixed(2)} px ${good ? "" : "DIFFERENT"}`,
      );
    }
    if (pairs.length < 5 || problems.length > 0 !== before) {
      failures++;
      console.log(
        before
          ? `${name}: no difference found without the rules`
          : `${name}: ${problems.join(", ")} differ from WebKit (${String(pairs.length)} labels)`,
      );
    }
  }
}
await server.stop(true);
if (failures) process.exit(1);
