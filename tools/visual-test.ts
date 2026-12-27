// Entry point of `just visual-test`: build the Web app on the Storybook mock
// server, then render it in the browsers and fonts pinned by the Nix dev shell.
//
//   bun tools/visual-test.ts                       compare with the baselines
//   bun tools/visual-test.ts --update-snapshots    accept intended changes
//
// Set MATRIX_VISUAL_DIST to an absolute directory to test an existing build.
import { mkdirSync, rmSync, symlinkSync } from "node:fs";
import { createServer } from "node:net";
import { fileURLToPath } from "node:url";
import { Command } from "./lib/command.ts";

const root = fileURLToPath(new URL("..", import.meta.url));
const { MATRIX_VISUAL_FONTS: fonts, MATRIX_VISUAL_PLAYWRIGHT: runner } = process.env;
if (fonts === undefined || runner === undefined) {
  console.error("visual-test: run inside the dev shell: nix develop -c just visual-test");
  process.exit(1);
}

async function run(command: string, args: string[], cwd: string, env: Record<string, string> = {}) {
  const { code } = await new Command(command, {
    args,
    cwd,
    env,
    stdout: "inherit",
    stderr: "inherit",
  }).spawn().status;
  if (code !== 0) process.exit(code);
}

/** Other worktrees may run this at the same time, so never use a fixed port. */
function freePort(): Promise<number> {
  return new Promise((resolve, reject) => {
    const server = createServer();
    server.once("error", reject);
    server.listen(0, "127.0.0.1", () => {
      const address = server.address();
      server.close(() =>
        typeof address === "object" && address !== null
          ? resolve(address.port)
          : reject(new Error("no port")),
      );
    });
  });
}

// The specs import the runner that nixpkgs ships with the pinned browsers.
const modules = `${root}tests/visual/node_modules`;
rmSync(modules, { recursive: true, force: true });
mkdirSync(modules);
symlinkSync(`${runner}/@playwright`, `${modules}/@playwright`);

const config = "../tests/visual/vite.config.ts";
for (const project of ["tests/visual", "tests/visual/app"]) {
  await run("node_modules/.bin/tsc", ["-p", `${project}/tsconfig.json`], root);
}
if (process.env.MATRIX_VISUAL_DIST === undefined) {
  await run(
    "node_modules/.bin/vite",
    ["build", "--config", config, "--logLevel", "error"],
    `${root}web`,
  );
  // The page of the new service: its client adapter and a service inside the page.
  const dist = `${root}node_modules/.cache/matrix-visual/dist`;
  for (const [source, name] of [
    ["next/gui/install.ts", "adapter.js"],
    ["tests/visual/app/newService.ts", "new-service.js"],
  ])
    await run(
      "bun",
      ["build", source, "--target", "browser", "--format", "iife", "--outfile", `${dist}/${name}`],
      root,
    );
}
await run(
  "node",
  [
    `${runner}/@playwright/test/cli.js`,
    "test",
    "--config",
    "tests/visual/playwright.config.ts",
    ...process.argv.slice(2),
  ],
  root,
  { FONTCONFIG_FILE: fonts, MATRIX_VISUAL_PORT: String(await freePort()) },
);
