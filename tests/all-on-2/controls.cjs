// Disposable installed guest only. The browser performs product actions.
// The harness provisions synthetic identities, cuts processes and reads evidence.

module.exports = async function controls({
  N,
  U,
  u,
  c,
  e,
  p,
  at,
  shot,
  signedIn,
  make,
  errors,
  eng,
  m,
  OUT,
}) {
  const { pause, until, assert } = U;
  const { capture, step, visible, btn, loc, key, record, samples, menus, expected } =
    require("./steps.cjs")({ p, shot, e, errors, OUT });
  let session, second;
  const drawer = async () => {
    if (m && (await btn(/^Open sessions$/).isVisible())) {
      await btn(/^Open sessions$/).tap();
      await pause(920);
    }
  };
  const menu = async () => {
    await drawer();
    if (m) await btn(new RegExp("^row actions " + session + "$")).click();
    else {
      await loc('[data-desktop-item="' + session + '"]').focus();
      await key("s");
    }
    await p.getByRole("menu").first().waitFor();
    await pause(220);
  };
  const action = async (name) => {
    await menu();
    await visible(p.getByRole("menuitem", { name })).click();
  };
  const delivered = async (text, id = session) => {
    await until(async () => (await N.ran(id)).some((t) => t.includes(text)), text, 24000);
    assert.equal((await N.ran(id)).filter((t) => t.includes(text)).length, 1);
    expected.push([id, text]);
  };
  const send = async (text, id = session, wait = true) => {
    await u.type(text);
    assert(await u.press(6000));
    await delivered(text, id);
    if (wait) await N.over(id, 18000);
  };
  const home = async () => {
    await at(session);
    await u.ed().waitFor({ timeout: 22000 });
    if (m && (await btn("Open Agent").isVisible()) && !(await btn("Open sessions").isVisible())) {
      await btn("Open Agent").click();
      await pause(650);
    }
  };
  const cut = async (n) => {
    samples["before" + n] = await N.ctl("memory");
    await N.ctl("cut/service");
    await N.ctl("cut/machine");
    await until(async () => !!(await N.sum(session)).session, "restart", 45000);
    await pause(3500);
    await send("after-cut-" + n);
    await second
      .pages()[0]
      .getByText("after-cut-" + n, { exact: false })
      .first()
      .waitFor({ timeout: 15000 });
    samples["after" + n] = await N.ctl("memory");
  };
  await step("sign-in", async () => {
    await signedIn();
    await u.load();
    await p.waitForFunction(() => window.matrixNewAccess === "ready", null, { timeout: 60000 });
    await pause(550);
    await capture("home");
  });
  await step("folder", async () => {
    await drawer();
    const create = btn(m ? /^Create$/i : /^New session \(/i);
    if (m) await create.tap();
    else await create.click();
    const form = p.getByRole("dialog", { name: "Create" });
    await form.getByRole("tab", { name: "Folder" }).click();
    await form.getByRole("textbox", { name: "Folder name" }).fill("Work");
    const defaults = loc("[data-folder-defaults-toggle]");
    if (await defaults.isVisible()) {
      await defaults.click();
      await pause(450);
      await capture("defaults");
      const provider = loc("[data-default-field=provider]");
      if (await provider.isVisible()) {
        await provider.click();
        await pause(450);
        await capture("provider-choices");
        const codex = loc("[data-default-value=codex]");
        if (await codex.isVisible()) await codex.click();
        else await btn(/Back to folder/i).click();
        await pause(400);
        await capture("default-provider");
      }
    }
    await form.getByRole("button", { name: /^Create folder/ }).click();
    await form.waitFor({ state: "hidden" });
    await drawer();
    await p.getByText("Work", { exact: true }).first().waitFor();
    await capture("folder");
  });
  if (
    !(await step("create", async () => {
      p.setDefaultTimeout(14000);
      session = await make("codex");
      await pause(650);
      p.setDefaultTimeout(3500);
      return session;
    }))
  )
    throw Error("Create failed");
  await step("prompt", async () => {
    await send("morning-one");
    await pause(550);
    await capture("session");
    await shot("prompt");
  });
  await step("device", async () => {
    second = await U.browser(eng === "chromium" ? "webkit" : "chromium", !m);
    await second.addCookies([
      {
        name: "__Host-session",
        value: "synthetic-second",
        url: e.url,
        secure: true,
        httpOnly: true,
      },
    ]);
    const q = second.pages()[0];
    q.on("pageerror", (err) => errors.push(String(err)));
    await q.goto(e.url + "?session=" + session);
    await q.waitForFunction(() => document.body.innerText.includes("morning-one"), null, {
      timeout: 30000,
    });
    await q.screenshot({ path: OUT + "/other.png" });
  });
  await step("menu", async () => {
    await menu();
    await capture("menu");
    await key("Escape");
    if (m) await key("Escape");
  });
  await step("rename", async () => {
    await action(/^Rename/);
    const field = loc("[data-rename-input],input[aria-label*=ename]");
    await field.fill("Visible source");
    await field.press("Enter");
    await until(async () => (await N.sum(session)).title === "Visible source", "saved title", 6000);
  });
  await home();
  await step("options", async () => {
    await btn(m ? /^options/i : /Open session run configuration/i).click();
    await pause(350);
    await capture("options");
    await key("Escape");
  });
  await step("held", async () => {
    p.setDefaultTimeout(12000);
    const g = await make("antigravity");
    await pause(900);
    p.setDefaultTimeout(5500);
    await u.type("hello-google");
    assert(await u.press());
    await until(async () => (await N.prompts(g)).includes("hello-google"), "first", 20000);
    await N.over(g, 10000);
    await u.type("fail 429");
    assert(await u.press());
    await until(async () => (await N.account({ tag: "status" })).holds.length, "hold", 19000);
    await pause(900);
    await capture("hold");
    if (await u.ed().isEditable()) {
      await u.type("must-wait");
      if (await btn(/^send$|Choose delivery mode/i).isEnabled()) await u.press(2000);
    }
    await pause(2200);
    const seen = await N.prompts(g);
    assert.deepEqual(seen, ["hello-google", "fail 429"]);
    return seen;
  });
  await home();
  p.setDefaultTimeout(6500);
  await step("cut-one", () => cut(1));
  await step("cut-two", () => cut(2));
  await home();
  p.setDefaultTimeout(4200);
  await step("attachment", async () => {
    const [picker] = await Promise.all([
      p.waitForEvent("filechooser", { timeout: 6000 }),
      btn(/attach image or file/i).click(),
    ]);
    await picker.setFiles({
      name: "sample.txt",
      mimeType: "text/plain",
      buffer: Buffer.from("sample text"),
    });
    await pause(1100);
    await capture("attachment");
    await send("attached-one");
    assert(e.paths.some((path) => path.startsWith("PUT /v1/uploads")));
  });
  await step("mention", async () => {
    await u.type("@fi");
    await pause(850);
    await capture("mention");
    await key("Escape");
    await u.clear();
  });
  await step("slash", async () => {
    await u.type("/");
    await pause(550);
    await capture("slash");
    await key("Escape");
    await u.clear();
  });
  await step("approval", async () => {
    await send("ask single", session, false);
    await u.card().waitFor({ timeout: 10000 });
    await pause(500);
    await capture("approval");
    const answers = p.locator('[role="radiogroup"] input[type="radio"]');
    if (m) {
      await answers.nth(2).tap();
      await pause(450);
      if (!(await answers.nth(2).isChecked())) await answers.nth(2).press("Space");
    } else {
      await answers.first().focus();
      await key("3");
      await pause(300);
      if (!(await answers.nth(2).isChecked())) await answers.nth(2).press("Space");
    }
    if (await btn(/^Submit/).isVisible()) await btn(/^Submit/).click();
    await N.over(session, 8000);
    const replies = await N.cx("replies", session);
    assert.deepEqual(replies.at(-1)?.reply.answers.pick.answers, ["Plain"]);
    return replies;
  });
  if (
    (await N.sum(session)).activity !== "idle" &&
    (await btn(/^(cancel|Stop current)/i)
      .isEnabled()
      .catch(() => false))
  )
    await btn(/^(cancel|Stop current)/i).click();
  await step("steer", async () => {
    await send("hang steer-one", session, false);
    await pause(850);
    await u.type("guide-one");
    await capture("running");
    await btn(m ? /choose delivery|enqueue message|^send$/i : /Choose delivery mode/).click();
    await pause(400);
    await capture("delivery");
    await loc("[data-delivery-command=steer]").click();
    await until(async () => (await N.cx("steers", session)).length, "steer log", 5000);
  });
  await step("queue", async () => {
    await u.type("waiting-one");
    assert(await u.press());
    await pause(800);
    if (!m && (await btn(/^Queue ·/).isVisible())) await btn(/^Queue ·/).click();
    await pause(450);
    await capture("queue");
    assert((await u.body()).includes("waiting-one"));
  });
  await step("draft", async () => {
    if (m) {
      await btn(/^message actions$/i).click();
      await pause(300);
      await capture("message-actions");
      await visible(p.getByText(/Cancel and keep in Drafts/i)).click();
    } else await btn("Back to Draft").click();
    await pause(500);
    await capture("draft");
    await until(
      async () =>
        (await N.api({ tag: "drafts", session })).items.some((x) => x.text === "waiting-one"),
      "draft",
      4000,
    );
  });
  await step("stop", async () => {
    await key("Escape");
    await btn(/^(cancel|Stop)/i).click();
    await pause(550);
    const confirm = p.getByRole("dialog").getByRole("button", { name: /^Stop/ });
    if (await confirm.isVisible()) await confirm.click();
    await pause(900);
    await capture("stopped");
    return (await N.sum(session)).activity;
  });
  await step("mute", async () => {
    await action(/^Mute notifications/);
    await pause(650);
    await menu();
    await visible(p.getByRole("menuitem", { name: /^Unmute/ })).click();
  });
  await step("move", async () => {
    if (m) await action(/^Move to folder/);
    else {
      await loc('[data-desktop-item="' + session + '"]').focus();
      await key("m");
    }
    await pause(400);
    await capture("move");
    if (m)
      await visible(p.getByText("Work", { exact: true }).filter({ visible: true }).last()).click();
    else {
      const pick = loc("[data-desktop-folder-row] [data-move-pick-label]");
      await key(await pick.getAttribute("data-move-pick-label"));
    }
    await pause(400);
    await drawer();
    await capture("moved");
  });
  if (!m)
    await step("explore", async () => {
      await home();
      await btn(/^Switch to Explore/).click();
      await btn(/^Switch to History/).click();
      await btn(/^Branches/).click();
      await capture("branches");
      await key("Escape");
    });
  await step("code", async () => {
    await home();
    await btn(m ? "Open code" : /^New work tab/).click();
    await pause(500);
    await capture("work");
    if (m) await btn("Worktree files").click();
    else {
      await visible(
        p.locator("[role=option],[role^=menuitem]").filter({ hasText: "Code" }),
      ).click();
      await btn("Show the Navigator").click();
      await loc("[data-review-navigator-tab=files]").click();
    }
    await pause(750);
    await capture("files");
    await shot("files");
    await btn(/^file$/i).click();
    await pause(800);
    await capture("file");
    await shot("file");
    if (m) {
      await btn("Git changes").click();
      await pause(750);
      await capture("changes");
      await btn("More review actions").click();
      await capture("review");
      await key("Escape");
      await btn(/^Open Agent/).click();
    } else
      for (const tab of ["changes", "history", "worktrees", "pulls"]) {
        await step(tab, async () => {
          if (await btn("Show the Navigator").isVisible()) await btn("Show the Navigator").click();
          await loc("[data-review-navigator-tab=" + tab + "]").click();
          await pause(700);
          await capture(tab);
        });
      }
  });
  await step("replace-dialog", async () => {
    await home();
    await action(/^Replace or fork/);
    await pause(650);
    await capture("replace");
    const start = e.log.length;
    await visible(p.getByRole("button", { name: /^Fork( to new session)?(?! with)/ })).click();
    await until(() => e.log.slice(start).some((x) => x.tag === "fork"), "fork", 9000);
    const target = e.log.slice(start).find((x) => x.tag === "fork").session;
    await until(async () => (await N.sum(target)).forked?.session === session, "fork stored", 8000);
    await pause(750);
    await capture("fork");
    return target;
  });
  await step("create-context", async () => {
    p.setDefaultTimeout(8000);
    try {
      await home();
      const copy = await make("codex", { source: "Visible source" });
      const command = e.log.find((x) => x.tag === "create" && x.session === copy);
      assert.deepEqual(command.sources, [session]);
      await pause(650);
      await capture("create-context");
      return copy;
    } finally {
      p.setDefaultTimeout(4200);
    }
  });
  await step("settings", async () => {
    await home();
    await drawer();
    await (m
      ? p.getByRole("button", { name: "Settings", exact: true }).last()
      : loc("[data-desktop-global-action=settings]")
    ).click();
    await pause(750);
    await capture("settings");
    await shot("settings");
    const attr = m ? "data-mobile-settings-route" : "data-settings-section";
    const choices = await p
      .locator("[" + attr + "]")
      .evaluateAll((els, a) => els.map((el) => [el.getAttribute(a), el.innerText]), attr);
    menus.routes = choices;
    for (const [id, title] of choices) {
      if (!id || /automation|browser/i.test(title)) continue;
      await step("settings-" + id, async () => {
        await loc("[" + attr + '="' + id + '"]').click();
        await pause(460);
        await capture("panel-" + id);
        if (!m && id === "10")
          for (const name of [
            "Session capacity",
            "Experiments",
            "Runtime metrics and About",
            "Session maintenance",
            "Sign out",
          ]) {
            await step(name, async () => {
              await btn(name).click();
              await pause(450);
              await capture(name);
            });
          }
        if (m) {
          const back = btn(/^Back/i);
          if (await back.isVisible()) await back.click();
          else await key("Escape");
          await pause(350);
        }
        return title;
      });
    }
  });
  await second?.close();
  await step("provider-census", async () => {
    const prompts = await N.cx("prompts"),
      steers = await N.cx("steers");
    const google = (await N.rows("prompts")).map((r) => r.text);
    samples.provider = { prompts, steers, google };
    return require("./census.cjs")(prompts, expected, google, steers);
  });
  record();
};
