// Run with Bun against an assembled page. No provider, Machine or login.
import { serve } from "./replay.mjs";
import { createRequire } from "node:module";
import { strict as assert } from "node:assert";

if (process.versions.bun) {
  const server = serve(process.argv[2], true);
  const child = Bun.spawn(["node", process.argv[1], String(server.url)], {
    stdout: "inherit", stderr: "inherit",
  });
  process.exit(await child.exited);
}

const { chromium, webkit } = createRequire(import.meta.url)(
  process.env.MATRIX_VISUAL_PLAYWRIGHT + "/playwright",
);
const session = "n-recorded";
const attempt = "a".repeat(64);
const end = "end:" + session + ":1";
for (const engine of [chromium, webkit]) {
  const browser = await engine.launch();
  try {
    for (const phone of [false, true]) for (const returned of [false, true]) {
      const actions = returned ? ["End", "End again"] : ["End", "End anyway", "Resume"];
      const context = await browser.newContext({
        viewport: phone ? { width: 402, height: 874 } : { width: 1440, height: 900 },
        isMobile: phone, hasTouch: phone, reducedMotion: "reduce", serviceWorkers: "block",
      });
      const page = await context.newPage();
      await page.clock.setFixedTime(new Date("2026-12-03T06:03:00Z"));
      page.setDefaultTimeout(10000);
      const commands = [];
      const provider = phone ? "antigravity" : "codex";
      const project = "/v1/projects";
      await page.route("**/v1/**", async route => {
        const req = route.request();
        const path = new URL(req.url()).pathname;
        if (path === project) {
          const response = await route.fetch();
          return route.fulfill({ json: { ...await response.json(), session_reload: true } });
        }
        if (path !== "/v1/commands") return route.continue();
        const body = req.postDataJSON();
        if (body.session === session && ["end_worker", "end_anyway", "resume"].includes(body.tag)) {
          commands.push(body);
          return route.fulfill({ json: { tag:"accepted", session, operation:body.operation } });
        }
        if (body.tag !== "list" && !(body.session === session && body.tag === "history"))
          return route.continue();
        const data = await (await route.fetch()).json();
        const row = data.summary ?? data.sessions.find(s => s.session === session);
        if (commands.length < actions.length) {
          row.provider = provider;
          row.login_scope = phone ? "google-main" : "codex-main";
          row.start = { tag:"unknown", attempt_id:attempt, link:"/sessions/" + session };
          row.queued = 1;
          if (returned && commands.length === 1) {
            // End was answered. The same worker returned and disappeared again.
            row.start = { tag:"ready" };
            row.worker = { state:"unknown", attempt_id:attempt };
            row.issue = { state:"held", input_id:"worker:returned:" + end,
              reason:"The worker returned after End. Check the worker, then choose End again through Reload." };
          } else if (commands.length === 2) row.again = "offered";
          else {
            row.worker = { state:"unknown", attempt_id:attempt };
            row.issue = { state:"held", input_id:commands.length ? "worker:force:" + end : attempt,
              reason:commands.length ? "Check the missing worker." : "Worker start unconfirmed." };
          }
          data.items?.push({prompt:"saved",text:"Only once",state:{tag:"held",reason:"Message saved."}});
        }
        return route.fulfill({ json:data });
      });
      try {
        await page.goto(process.argv[2] + "?session=" + session);
        const button = name => page.getByRole("button", { name }).filter({visible:true}).first();
        for (const action of actions) {
          await button("Reload session runtime").click();
          await page.getByRole("dialog").filter({hasText:"Reload this session?"}).getByRole("button", { name:/^Reload$/i }).click();
          // Once no worker is left, Reload is the whole answer.
          if (action !== "Resume") await button(new RegExp("^" + action + "$")).click();
          await page.getByText("Reload this session?", {exact:true}).waitFor({state:"hidden"});
        }
        assert.deepEqual(commands.map(c => c.tag), returned ? ["end_worker","end_worker"] : ["end_worker","end_anyway","resume"]);
        assert.equal(commands[0].attempt_id, attempt);
        if (returned) {
          assert.equal(commands[1].attempt_id, attempt);
          assert.notEqual(commands[1].operation, commands[0].operation);
        } else assert.equal(commands[1].end_id, end);
        console.log(engine.name(), phone ? "phone" : "desktop", provider, actions.join(", "), "ok");
      } catch (e) {
        console.error((await page.locator("body").innerText()).slice(-800));
        throw e;
      } finally {
        // Finish any list or history reads before disposing their responses.
        await page.unrouteAll({ behavior: "wait" });
        await context.close();
      }
    }
  } finally {
    await browser.close();
  }
}
