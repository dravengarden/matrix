// Run with the pinned Playwright after building the static page.
// Every URL, including the sign-in redirect, is intercepted locally.
const assert = require("node:assert/strict");
const { createRequire } = require("node:module");
const { resolve } = require("node:path");
// Playwright and both browsers come from the pinned shell together.
const load = createRequire(resolve(process.env.MATRIX_VISUAL_PLAYWRIGHT, "playwright/package.json"));
const { chromium, webkit } = load("playwright");
const root = process.argv[2] ?? resolve(__dirname, "../target/web");

async function flow(browser, width) {
  const phone = width < 720;
  const context = await browser.newContext({
    viewport: { width, height: phone ? 740 : 900 },
    hasTouch: phone,
    serviceWorkers: "block",
  });
  const page = await context.newPage();
  page.setDefaultTimeout(3500);
  const failures = [];
  const creates = [];
  let signedIn = false;
  let visits = 0;
  let owner = "first";
  let expireWrite = false;
  let loseCreate = false;
  const sessions = [];
  const writes = [];
  const refused = {
    status: 401,
    json: { tag: "error", field: "caller", rule: "sign-in required", value: "refused" },
  };
  page.on("pageerror", (error) => failures.push(error.message));
  const origin = "https://fixture.invalid";
  const address = "https://auth.openai.com/codex/device";
  let confirmed = false;
  let signOuts = 0;
  await page.context().addInitScript(() => {
    window.copies = [];
    Object.defineProperty(navigator, "clipboard", {
      value: { writeText: async value => window.copies.push(value) },
    });
  });
  await page.context().route("**/*", async (route) => {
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
      if (path === "/auth/sign-out" && request.method() === "POST") {
        signedIn = false;
        signOuts++;
        return route.fulfill({status: 204});
      }
      if (path === "/v1/account") {
        const status = { owner, login_confirmed: confirmed, brake_unseen: false, holds: [] };
        if (request.postDataJSON().tag === "login_status") {
          status.login = { state: "sent", request_id: "sample", generation: 2,
            verification_url: address, user_code: "SAMPLE", expires_at_ms: Date.now()+120000 };
        }
        return route.fulfill(signedIn ? { json: status } : refused);
      }
      if (path === "/v1/commands") {
        const q = request.postDataJSON();
        if (q.tag === "list") {
          if (!signedIn)
            return route.fulfill({
              status: 401,
              json: { tag: "error", field: "caller", rule: "sign-in required", value: "refused" },
            });
          return route.fulfill({ json: { tag: "listing", sessions } });
        }
        if (q.tag === "history") {
          if (!signedIn) return route.fulfill(refused);
          const summary = sessions.find(s => s.session === q.session);
          return route.fulfill(summary ? { json: { tag: "record", summary, items: [{prompt:"start",text:"Build a clock",state:{tag:"running"}}] } } :
            { status: 400, json: { tag: "error", field: "session", rule: "missing", value: "" } });
        }
        writes.push(q);
        if (expireWrite) {
          expireWrite = false;
          signedIn = false;
          return route.fulfill(refused);
        }
        if (q.tag === "create" && signedIn) {
          if (loseCreate) return route.abort();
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
  assert.equal(await page.locator("#expiry").isVisible(), false);
  await page.evaluate(() => {
    localStorage.setItem("matrix.signin.started", String(Date.now() - 56 * 60000));
    window.dispatchEvent(new Event("online"));
  });
  await page.locator("#expiry").filter({hasText: "may end soon"}).waitFor();
  await page.getByRole("button",{name:"Sign in to Codex"}).click();
  await page.locator("#loginUrl").waitFor();
  assert.equal(await page.locator("#loginUrl").getAttribute("href"), address);
  await page.getByRole("button", {name:"Copy address"}).click();
  await page.getByRole("button", {name:"Copy code"}).click();
  assert.deepEqual(await page.evaluate(() => window.copies), [address,"SAMPLE"]);
  await page.locator("#loginClose").click();
  assert.equal(await page.locator("#loginUrl").getAttribute("href"), null);
  confirmed = true;
  const generated = await name.inputValue();
  assert.match(generated, /^n-[a-z0-9-]+$/);
  assert.equal(await name.evaluate((input) => input.checkValidity()), true);
  await page.reload();
  await name.waitFor();
  assert.notEqual(await name.inputValue(), generated);
  const choice = page.getByRole("combobox", { name: "Provider" });
  assert.equal(await choice.inputValue(), "codex");
  assert.deepEqual(await choice.locator("option").allTextContents(), ["Codex"]);
  await name.fill("invalid");
  await page.locator("#createButton").click();
  await page.getByText(/must begin with n-/i).waitFor();
  assert.equal(writes.length, 0);
  await name.fill("n-edited");
  await page.getByRole("button", { name: "Create session" }).click();
  await page.getByText(/already used/).waitFor();
  assert.equal(creates.length, 1);
  assert.equal(creates[0].session, "n-edited");
  assert.equal(creates[0].provider, "codex");
  assert.equal(await name.inputValue(), "n-edited");
  const expire = async () => {
    signedIn = false;
    await page.evaluate(() => window.dispatchEvent(new Event("online")));
    await link.waitFor();
  };
  const first = page.locator("#first");
  const text = page.locator("#text");
  const submit = page.locator("#createButton");
  await first.fill("private first prompt");
  await expire();
  assert.equal(await page.locator("form:visible").count(), 0);
  await link.click();
  await first.waitFor();
  assert.equal(await first.inputValue(), "private first prompt");
  assert.equal(await name.inputValue(), "n-edited");
  expireWrite = true;
  await submit.click();
  await link.waitFor();
  await link.click();
  await first.waitFor();
  assert.equal(await first.inputValue(), "private first prompt");
  await page.locator("#notice").filter({ hasText: /not sent/i }).waitFor();
  assert.equal(writes.length, 2);
  sessions.push({session:"n-one", provider:"codex", start:{tag:"ready"}});
  const sidebar = async () => {
    if (phone) await page.locator("#toggle").click();
  };
  await page.locator("#list button").first().waitFor({state:"attached"});
  await sidebar();
  await page.locator("#list button").first().click();
  await page.locator("#title").filter({hasText:"Build a clock"}).waitFor();
  await text.fill("private draft");
  await expire();
  const other = await page.context().newPage();
  await other.goto(origin + "/auth/sign-in", {waitUntil:"commit"});
  await other.locator("#text").waitFor();
  await other.close();
  await page.bringToFront();
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await text.waitFor();
  assert.equal(await text.inputValue(), "private draft");
  await text.fill("private prompt just sent");
  expireWrite = true;
  await page.locator("#send").click();
  await link.waitFor();
  await link.click();
  await text.waitFor();
  assert.equal(await text.inputValue(), "private prompt just sent");
  await page.locator("#notice").filter({ hasText: /not sent/i }).waitFor();
  assert.equal(writes.length, 3);
  await sidebar();
  await page.locator("#new").click();
  assert.equal(await first.inputValue(), "private first prompt");
  loseCreate = true;
  await submit.click();
  await page.getByText("Send again").waitFor();
  await expire();
  owner = "second";
  await link.click();
  await text.waitFor();
  assert.equal(await text.inputValue(), "");
  assert.equal(await page.getByText("Send again").count(), 0);
  assert.doesNotMatch(await page.innerText("body"), /private|n-edited/);
  await sidebar();
  await page.locator("#new").click();
  assert.equal(await first.inputValue(), "");
  await expire();
  owner = "first";
  await link.click();
  await page.getByText("Send again").waitFor();
  assert.match(await page.innerText("#uncertain"), /private first prompt/);
  assert.equal(writes.length, 4);
  assert.doesNotMatch(await page.innerText("#uncertain"), /Outcome unknown|create ·/);
  await sidebar();
  await page.getByRole("button", {name:"Sign out", exact:true}).click();
  await link.waitFor();
  assert.equal(signOuts, 1);
  assert.deepEqual(failures, []);
  await context.close();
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
