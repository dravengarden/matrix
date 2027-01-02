// look.mts URL PAUSE: does the public page start for somebody who is not signed in? Reads only.
// 0: yes, 3: yes, after an empty 503 (`fetch` in page.py says what that means), 1: no.
import { createRequire } from "node:module";
const { chromium } = createRequire(import.meta.url)(`${process.env["MATRIX_VISUAL_PLAYWRIGHT"]}/playwright`);
const browser = await chromium.launch();
try {
  const page = await browser.newPage();
  const errors: string[] = [];
  page.on("pageerror", (error: Error) => errors.push(error.message));
  const start = Date.now();
  let answer = await page.goto(process.argv[2] ?? "", { timeout: 60_000 });
  const turnedAway = answer?.status() === 503 && !(await answer.body()).length;
  for (let look = 0; turnedAway && look < 4 && [502, 503].includes(answer?.status() ?? 0); look++) {
    await page.waitForTimeout(Number(process.argv[3]) * 1000);
    answer = await page.goto(process.argv[2] ?? "", { timeout: 60_000 });
  }
  if (turnedAway && !answer?.ok()) throw new Error(`the service turns the page away: ${answer?.status()}`);
  await page.getByText(/sign in/i).filter({ visible: true }).first().waitFor({ timeout: 60_000 });
  await page.waitForTimeout(2000);
  console.log("page shown after", Date.now() - start, "ms, errors:", errors.length ? errors : "none");
  process.exitCode = errors.length ? 1 : turnedAway ? 3 : 0;
} finally {
  await browser.close();
}
