module.exports = async function gaps({ N, U, u, p, at, shot, signedIn, make, errors, m, OUT, e }) {
  const { pause, until, assert } = U;
  const { step, capture, visible, btn, loc, key, menus, record } = require("./steps.cjs")({
    p,
    shot,
    e,
    errors,
    OUT,
  });
  await signedIn();
  p.setDefaultTimeout(15000);
  const s = await make("codex");
  await pause(650);
  const send = async (t) => {
    await u.type(t);
    assert(await u.press());
    await until(async () => (await N.ran(s)).includes(t), t, 22000);
  };
  await send("trace-control");
  await N.over(s);
  await pause(900);
  p.setDefaultTimeout(4200);
  const home = async () => {
    await p.goto("about:blank");
    await at(s);
    await u.ed().waitFor({ timeout: 13000 });
    await pause(1100);
  };
  const drawer = async () => {
    if (m && (await btn(/^Open sessions$/).isVisible())) {
      await btn(/^Open sessions$/).tap();
      await pause(850);
    }
  };
  const menu = async (name) => {
    await drawer();
    if (m) {
      await btn("row actions " + s).tap();
      await pause(600);
    } else {
      await loc('[data-desktop-item="' + s + '"]').focus();
      await key("s");
    }
    await visible(p.getByRole("menuitem", { name })).click();
    await pause(750);
  };
  const opts = async () => {
    await btn(m ? /^options/i : /Open session run configuration/i).click();
    await pause(750);
  };
  const confirm = async (name) => {
    const b = visible(p.getByRole("dialog").getByRole("button", { name }));
    if (await b.isVisible()) await b.click();
    await pause(650);
  };
  await step("side", async () => {
    await btn(/ask a side question|^side question/i).click();
    const input = loc('textarea[aria-label="Side question"]');
    await input.fill("one question");
    await loc('button[aria-label="Send"]').click();
    await pause(4200);
    await capture("side");
    return e.paths.filter((x) => x.includes("side")).slice(-7);
  });
  await step("follow", async () => {
    await home();
    await capture("top");
    const button = btn(/auto-scroll|follow (the )?(end|conversation)|follow live/i);
    await button.click();
    await pause(600);
    await capture("follow");
  });
  await step("folder", async () => {
    await home();
    await drawer();
    await capture("drawer");
    await btn(/^(Focus|Show) current session/i).click();
    await pause(650);
    await capture("focused");
    if (await btn(/^Focus current session/).isVisible())
      await btn(/^Focus current session/).click();
    await pause(550);
    await capture("folded");
  });
  if (m)
    await step("info", async () => {
      await home();
      await menu(/^Info/);
      await capture("info");
    });
  await step("pages", async () => {
    await home();
    await menu(/^Page view/);
    await capture("pages");
  });
  await step("branches", async () => {
    await home();
    await menu(/^Conversation/);
    await capture("branches");
  });
  await step("context", async () => {
    await home();
    await opts();
    await capture("context");
    if (m) await btn("Expand session actions").click();
    else await key("Escape");
    await pause(500);
    await capture("actions");
    const b = btn(/compact conversation|^Compact$/i);
    if ((await b.isVisible()) && (await b.isEnabled())) {
      await b.click();
      await pause(1500);
      await capture("compact");
    }
  });
  await step("model", async () => {
    await home();
    await opts();
    await btn(m ? /^Medium$/i : /^Medium$/i).click();
    await pause(650);
    await capture("effort");
    await visible(
      p.getByRole("option", { name: /^High\b/i }).or(p.getByRole("menuitem", { name: /^High\b/i })),
    ).click();
    await pause(450);
    await confirm(/^Apply|^Confirm/);
    await capture("effort-applied");
    return e.log.filter((x) => x.tag === "set_option");
  });
  if (m)
    await step("mode", async () => {
      await home();
      await opts();
      await btn(/^Full access$/).click();
      await visible(p.getByRole("option", { name: /^Workspace access/ })).click();
      await pause(850);
      await confirm(/^Apply|^Confirm/);
      await capture("mode");
      return e.log.filter((x) => x.tag === "set_option");
    });
  await step("sign-in-scope", async () => {
    await home();
    await opts();
    await btn(/manage account sign-ins/i).click();
    await pause(800);
    await capture("sign-in-scope");
  });
  if (m)
    await step("fullscreen", async () => {
      await home();
      await btn(/^fullscreen editor$/i).tap();
      await pause(850);
      await capture("fullscreen");
    });
  await step("message", async () => {
    await home();
    const msg = loc("[data-message-copy-role=assistant]");
    if (m) await msg.tap();
    else {
      await msg.hover();
      await msg.click();
    }
    await pause(550);
    await capture("message");
    if (m) await btn(/^Pin to Review Tab/i).tap();
    else await key("y");
    await pause(950);
    await capture("done-message");
  });
  for (const hash of ["drafts", "evals"])
    await step(hash, async () => {
      await p.goto("about:blank");
      await u.load("#" + hash);
      await pause(3500);
      await capture(hash);
      return p.url().split("#").at(1) ?? "no hash";
    });
  await step("settings", async () => {
    await home();
    await drawer();
    await (m
      ? p.getByRole("button", { name: "Settings", exact: true }).last()
      : loc("[data-desktop-global-action=settings]")
    ).click();
    await pause(950);
    await capture("settings");
    const attr = m ? "data-mobile-settings-route" : "data-settings-section";
    const choices = await p
      .locator("[" + attr + "]")
      .evaluateAll((els, a) => els.map((el) => [el.getAttribute(a), el.innerText]), attr);
    for (const [id, title] of choices) {
      if (!id || /automation|browser/i.test(title)) continue;
      await step("settings-" + id, async () => {
        await loc("[" + attr + '="' + id + '"]').click();
        await pause(950);
        await capture("panel-" + id);
        if (!m && id === "10")
          for (const name of [
            "Session capacity",
            "Experiments",
            "Runtime metrics and About",
            "Session maintenance",
          ]) {
            await step(name, async () => {
              await btn(name).click();
              await pause(750);
              await capture(name);
            });
          }
        if (m) {
          const back = btn(/^Back/i);
          if (await back.isVisible()) await back.click();
          else await key("Escape");
          await pause(380);
        }
        return title;
      });
    }
  });
  record();
};
