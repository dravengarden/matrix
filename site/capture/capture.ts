// Take the product pictures of the public website:
//
//   nix develop -c bun site/capture/capture.ts
//
// Builds the real Web app on the Storybook mock server with the invented data
// of `world.ts`, opens it in the pinned browsers and writes lossy WebP files to
// `site/assets/shots`. Look at every picture before you commit it.
import { mkdir, mkdtemp, rm } from "node:fs/promises";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../..", import.meta.url));
const runner = process.env.MATRIX_VISUAL_PLAYWRIGHT;
const fonts = process.env.MATRIX_VISUAL_FONTS;
if (runner === undefined || fonts === undefined) {
  throw new Error("run inside the dev shell: nix develop -c bun site/capture/capture.ts");
}
// The browsers read their fonts from here, like in `just visual-test`.
process.env.FONTCONFIG_FILE = fonts;

async function run(command: string[], cwd = root): Promise<void> {
  const code = await Bun.spawn(command, { cwd, stdout: "inherit", stderr: "inherit" }).exited;
  if (code !== 0) throw new Error(`${command[0]} failed`);
}

const dist = join(root, "node_modules/.cache/matrix-capture/dist");
if (process.env.MATRIX_CAPTURE_REUSE === undefined) {
  await run(
    ["node_modules/.bin/vite", "build", "-c", "../site/capture/vite.config.ts", "-l", "error"],
    join(root, "web"),
  );
}

const server = Bun.serve({
  hostname: "127.0.0.1",
  port: 0,
  async fetch(request) {
    const { pathname } = new URL(request.url);
    if (pathname === "/version") return Response.json({ version: "demo" });
    if (pathname === "/healthz") return new Response("ok");
    const file = Bun.file(join(dist, pathname));
    if (pathname !== "/" && (await file.exists())) return new Response(file);
    return new Response(Bun.file(join(dist, "index.html")));
  },
});
const origin = `http://127.0.0.1:${String(server.port)}`;

const { chromium, webkit } = await import(`${runner}/playwright-core/index.js`);
const output = join(root, "site/assets/shots");
const temporary = await mkdtemp(join(root, "node_modules/.cache/matrix-capture/png-"));
await mkdir(output, { recursive: true });

const DESKTOP = { viewport: { width: 1320, height: 860 }, deviceScaleFactor: 2 };
const PHONE = {
  viewport: { width: 390, height: 800 },
  deviceScaleFactor: 2,
  hasTouch: true,
  isMobile: true,
};

// biome-ignore lint: the pinned runner ships no types on this path
type Page = any;

interface Shot {
  readonly name: string;
  readonly phone?: boolean;
  readonly width: number;
  /** Only this part of the window, in CSS pixels. */
  readonly clip?: { x: number; y: number; width: number; height: number };
  readonly show?: (page: Page) => Promise<void>;
}

const approval = async (page: Page): Promise<void> => {
  await page.evaluate(() =>
    (globalThis as unknown as { matrixCapture: { approval(): void } }).matrixCapture.approval(),
  );
  await page.getByText("Permission required").first().waitFor();
};

const SHOTS: Shot[] = [
  {
    name: "desktop-team",
    width: 1980,
    show: async (page) => {
      await page.locator(".cm-content").first().click();
      await page.keyboard.press("i");
      await page.keyboard.type("Good catch. Does the night ferry page have the same bug?");
      await page.keyboard.press("Escape");
      await approval(page);
    },
  },
  {
    name: "diff",
    width: 1436,
    clip: { x: 302, y: 97, width: 718, height: 512 },
    show: async (page) => {
      await page.keyboard.press("Escape");
      await page.keyboard.press("Space");
      await page.keyboard.type("v");
      await page.getByRole("button", { name: /Review all 3 changes/ }).click();
      await page.keyboard.press("Escape");
      await page.keyboard.press("Space");
      await page.keyboard.type("z");
    },
  },
  {
    name: "review",
    width: 1288,
    clip: { x: 676, y: 98, width: 644, height: 306 },
    show: async (page) => {
      await page.getByText("Clock changes · r").first().click();
    },
  },
  { name: "phone-approval", phone: true, width: 780, show: approval },
  {
    name: "phone-sessions",
    phone: true,
    width: 780,
    show: async (page) => {
      await page.getByRole("button", { name: "Open sessions" }).first().click();
    },
  },
];

const only = process.argv.slice(2);
try {
  for (const shot of SHOTS.filter(({ name }) => only.length === 0 || only.includes(name))) {
    for (const theme of ["light", "dark"] as const) {
      const browser = await (shot.phone ? webkit : chromium).launch();
      const context = await browser.newContext({
        ...(shot.phone ? PHONE : DESKTOP),
        baseURL: origin,
        colorScheme: theme,
        locale: "en-US",
        serviceWorkers: "block",
        timezoneId: "UTC",
      });
      const page = await context.newPage();
      await page.clock.setFixedTime(Date.UTC(2026, 11, 3, 8, 0, 0));
      await page.goto("/");
      await page.getByText("ready to push").first().waitFor();
      await page.waitForTimeout(4_000);
      await shot.show?.(page);
      await page.waitForTimeout(2_500);
      const text: string = await page.evaluate(() => document.body.innerText);
      const found = /.*\b(?:hawk|falcon|ovh|draven|cowboy|columbus|stormbird)\b.*/iu.exec(text);
      if (found) throw new Error(`${shot.name} shows private text: ${found[0]}`);
      const png = join(temporary, `${shot.name}-${theme}.png`);
      await page.screenshot({ path: png, clip: shot.clip, animations: "disabled", caret: "hide" });
      await browser.close();
      const file = join(output, `${shot.name}-${theme}.webp`);
      await run([
        "cwebp",
        "-quiet",
        "-q",
        "82",
        "-resize",
        String(shot.width),
        "0",
        png,
        "-o",
        file,
      ]);
      console.log(file);
    }
  }
} finally {
  await server.stop(true);
  await rm(temporary, { recursive: true });
}
