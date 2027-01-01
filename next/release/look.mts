// Does the public page start for somebody who is not signed in? Reads only.
import { createRequire } from "node:module";
const { chromium } = createRequire(import.meta.url)(`${process.env["MATRIX_VISUAL_PLAYWRIGHT"]}/playwright`);
const [site = "", forward] = process.argv.slice(2);
const browser = await chromium.launch({
  args: forward ? [`--host-resolver-rules=MAP ${new URL(site).hostname}:443 ${forward}`] : [],
});
try {
  const page = await browser.newPage();
  const errors: string[] = [];
  page.on("pageerror", (error: Error) => errors.push(error.message));
  const start = Date.now();
  await page.goto(site, { timeout: 60_000 });
  await page.getByText(/sign in/i).filter({ visible: true }).first().waitFor({ timeout: 60_000 });
  await page.waitForTimeout(2000);
  console.log("page shown after", Date.now() - start, "ms, errors:", errors.length ? errors : "none");
  process.exitCode = errors.length ? 1 : 0;
} finally {
  await browser.close();
}
