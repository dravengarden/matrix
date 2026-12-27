// Run with the pinned Playwright after building the static page.
// Every URL, including the sign-in redirect, is intercepted locally.
const assert = require("node:assert/strict");
const { chromium, webkit } = require("playwright");
const { resolve } = require("node:path");
const root = resolve(__dirname, "../target/web");

async function flow(browser, width) {
  const phone = width < 720;
  const page = await browser.newPage({
    viewport: { width, height: phone ? 740 : 900 },
    hasTouch: phone,
    serviceWorkers: "block",
  });
  page.setDefaultTimeout(3500);
  const failures = [];
  const creates = [];
  let signedIn = false;
  let visits = 0;
  page.on("pageerror", (error) => failures.push(error.message));
  const origin = "https://fixture.invalid";
  await page.route("**/*", async (route) => {
    const request = route.request();
    const url = new URL(request.url());
    const path = url.pathname;
    if (url.origin === origin) {
      if (["/", "/app.css", "/app.js"].includes(path))
        return route.fulfill({ path: root + (path === "/" ? "/index.html" : path) });
      if (path === "/auth/sign-in" && request.method() === "GET") {
        visits++;
        signedIn = true;
        return route.fulfill({
          contentType: "text/html",
          body: '<script>location.replace("/")</script>',
        });
      }
      if (path === "/v1/account") return route.fulfill({ status: 404 });
      if (path === "/v1/commands") {
        const q = request.postDataJSON();
        if (q.tag === "list") {
          if (!signedIn)
            return route.fulfill({
              status: 401,
              json: { tag: "error", field: "caller", rule: "sign-in required", value: "refused" },
            });
          return route.fulfill({ json: { tag: "listing", sessions: [] } });
        }
        if (q.tag === "create" && signedIn) {
          creates.push(q);
          return route.fulfill({
            status: 400,
            json: { tag: "error", field: "session", rule: "already used", value: "" },
          });
        }
      }
    }
    failures.push(path);
    return route.abort();
  });
  const link = page.getByRole("link", { name: "Sign in", exact: true });
  await page.goto(origin);
  await link.waitFor();
  assert.equal(visits, 0);
  assert.equal(await link.getAttribute("href"), "/auth/sign-in");
  assert.equal(await page.locator("a:visible, button:visible, form:visible").count(), 1);
  assert.doesNotMatch(await page.innerText("body"), /caller|refused|session ID/i);
  if (phone) await link.tap();
  else await link.click();
  const name = page.getByLabel("Session ID");
  await name.waitFor();
  assert.equal(visits, 1);
  const generated = await name.inputValue();
  assert.match(generated, /^n-[a-z0-9-]+$/);
  assert.equal(await name.evaluate((input) => input.checkValidity()), true);
  await page.reload();
  await name.waitFor();
  assert.notEqual(await name.inputValue(), generated);
  const choice = page.getByRole("combobox", { name: "Provider" });
  assert.equal(await choice.inputValue(), "codex");
  assert.deepEqual(await choice.locator("option").allTextContents(), ["Codex"]);
  await name.fill("n-edited");
  await page.getByRole("button", { name: "Create session" }).click();
  await page.getByText(/already used/).waitFor();
  assert.equal(creates.length, 1);
  assert.equal(creates[0].session, "n-edited");
  assert.equal(creates[0].provider, "codex");
  assert.equal(await name.inputValue(), "n-edited");
  signedIn = false;
  await link.waitFor();
  assert.equal(await page.locator("form:visible").count(), 0);
  assert.deepEqual(failures, []);
  await page.close();
}

async function run() {
  for (const engine of [chromium, webkit]) {
    const browser = await engine.launch();
    try {
      for (const width of [390, 1366]) {
        await flow(browser, width);
        console.log(engine.name(), width, "passed");
      }
    } finally {
      await browser.close();
    }
  }
}
run().catch((error) => {
  console.error(error);
  process.exitCode = 1;
});
