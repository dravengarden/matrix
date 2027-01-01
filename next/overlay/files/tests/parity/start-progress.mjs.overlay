// Run in the pinned shell with an assembled page directory. No service or account.
import assert from "node:assert/strict";
import { readFileSync, statSync } from "node:fs";
import { createRequire } from "node:module";
const { chromium, webkit } = createRequire(import.meta.url)(process.env.MATRIX_VISUAL_PLAYWRIGHT + "/playwright");
const root = process.argv[2];
const html = readFileSync(root + "/index.html", "utf8");
const manifest = html.match(/id="start-bytes">([^<]+)/);
assert.ok(manifest, "missing startup byte totals");
const assets = JSON.parse(manifest[1]);
for (const [file, [size]] of Object.entries(assets)) assert.equal(size, statSync(root + file).size);
for (const [engine, phone] of [[chromium, false], [webkit, true]]) {
  const browser = await engine.launch();
  try {
    const page = await browser.newPage({
      viewport: phone ? { width: 390, height: 844 } : { width: 1440, height: 900 },
      isMobile: phone, hasTouch: phone, reducedMotion: "reduce", serviceWorkers: "block",
    });
    const files = Object.entries(assets).filter(([, [, mask]]) => mask & (phone ? 2 : 1));
    assert.ok(files.some(([name]) => name.includes(phone ? "/MobileApp-" : "/DesktopApp-")));
    assert.ok(!files.some(([name]) => name.includes(phone ? "/DesktopApp-" : "/MobileApp-")));
    const total = files.reduce((sum, [, [size]]) => sum + size, 0);
    const guard = readFileSync("next/install/start-guard.js", "utf8");
    assert.ok(html.includes(guard));
    await page.route("**/*", route => route.fulfill({contentType:"text/html", body:
      '<script type="application/json" id="start-bytes">' + manifest[1] + '</script><div id="root"><div id="app-splash"></div></div>'}));
    const requests = [];
    page.on("request", request => requests.push(request.url()));
    await page.goto("http://localhost/");
    await page.clock.install();
    await page.evaluate(() => {
      window.resources = [];
      performance.getEntriesByType = () => window.resources;
    });
    await page.addScriptTag({content: guard});
    const tick = ms => page.clock.fastForward(ms);
    const bar = page.getByRole("progressbar");
    const value = () => bar.getAttribute("aria-valuenow", {timeout: 1000});
    const add = rows => page.evaluate(rows => {
      for (const [file, [size]] of rows)
        window.resources.push({name:location.origin + file, decodedBodySize:size, transferSize:0});
    }, rows);
    const cached = files.slice(0, 8);
    await add([...cached, ...cached]);
    await tick(7500);
    assert.equal(await bar.count(), 0);
    await tick(1000);
    assert.deepEqual(requests, ["http://localhost/"]);
    const percent = Math.floor(100 * cached.reduce((sum, [, [size]]) => sum + size, 0) / total);
    assert.equal(await value(), String(percent));
    await page.evaluate(() => { window.resources = []; });
    await tick(1000);
    assert.equal(await value(), String(percent));
    // A single unfinished file moves the meter. A retry cannot count it twice.
    const [file, [size]] = files.slice(8).sort((a,b) => b[1][0] - a[1][0])[0];
    await page.evaluate(([path, bytes]) => {
      Object.defineProperty(navigator, "serviceWorker", {value:{controller:{
        postMessage(data, [port]) {
          if (data.type === "matrix.start-bytes")
            port.postMessage([[path, bytes], [path, bytes], [path, 1]]);
        },
      }}});
    }, [file, Math.floor(size / 2)]);
    await tick(1000);
    await page.waitForTimeout(100);
    await tick(1000);
    const partial = cached.reduce((sum, [, [n]]) => sum + n, Math.floor(size / 2));
    assert.equal(await value(), String(Math.floor(100 * partial / total)));
    await tick(9000);
    assert.match(await page.innerText("body"), /Waiting/);
    await add(files);
    await tick(1000);
    assert.match(await page.innerText("body"), /Starting Matrix/);
    assert.equal(await page.locator('[aria-valuenow="100"]').count(), 0);
    await tick(12000);
    assert.ok(await page.getByText("Open again").isVisible());
    await page.evaluate(() => { document.querySelector("#root").innerHTML = "<main>Ready</main>"; });
    await tick(1000);
    assert.equal(await page.locator("#start-note").count(), 0);
    await page.reload();
    await page.evaluate(() => document.getElementById("start-bytes").remove());
    await page.addScriptTag({content: guard});
    await tick(8500);
    assert.equal(await value(), null);
    assert.doesNotMatch(await page.innerText("body"), /%|parts/);
    await page.evaluate(() => {
      localStorage.setItem("draft", "keep");
      sessionStorage.setItem("matrix:start-guard", "4");
    });
    await tick(22000);
    await Promise.all([
      page.waitForURL(/cowboy-recover=/, {timeout:5000}),
      page.getByText("Open again").click({timeout:5000}),
    ]);
    assert.equal(await page.evaluate(() => sessionStorage.getItem("matrix:start-guard")), null);
    assert.equal(await page.evaluate(() => localStorage.getItem("draft")), "keep");
    console.log(engine.name(), files.length, total, "OK");
  } finally {
    await browser.close();
  }
}
