// Visible page actions only. Addresses exercise the documented deep links.
module.exports = async function library({
  N,
  U,
  u,
  p,
  e,
  shot,
  at,
  m,
  signedIn,
  make,
  errors,
  OUT,
}) {
  const { assert, pause, until } = U;
  const { step, capture, btn, key, loc, visible, record } = require("./steps.cjs")({
    p,
    shot,
    e,
    errors,
    OUT,
  });
  const drawer = async () => {
    if (m && (await btn(/^Open sessions$/).isVisible())) {
      await btn(/^Open sessions$/).tap();
      await pause(800);
    }
  };
  await signedIn();
  p.setDefaultTimeout(12000);
  const s = await make("codex");
  await u.type("message-one");
  assert(await u.press());
  await N.over(s);
  await pause(500);
  p.setDefaultTimeout(3200);
  const open = async () => {
    const msg = loc("[data-message-copy-role=assistant]");
    if (m) await msg.tap();
    else {
      await msg.hover();
      await msg.click();
    }
    await pause(450);
    await capture("actions");
  };
  await step("copy", async () => {
    await open();
    if (m) await btn(/^Copy message$/).tap();
    else await key("y");
    await pause(250);
    await capture("copy");
  });
  await step("pin", async () => {
    await open();
    if (m) await btn(/^Pin to Review Tab/).tap();
    else await key("Shift+p");
    await pause(800);
    await capture("pin");
  });
  if (!m)
    await step("document", async () => {
      await at(s);
      await open();
      await key("Shift+l");
      await pause(900);
      await capture("document");
    });
  await step("search", async () => {
    await at(s);
    await drawer();
    await capture("drawer");
    if (!m) await btn(/^Search workspace/).click();
    const field = loc('input[placeholder*="earch"],input[type=search],input[aria-label*="earch"]');
    await field.fill("absent-name");
    await pause(430);
    await capture("none");
    await field.fill("New session");
    await pause(430);
    await capture("matches");
    await key("Escape");
  });
  await step("info", async () => {
    await at(s);
    await drawer();
    if (m) {
      await btn("row actions " + s).click();
      await p.getByRole("menuitem", { name: "Info" }).click();
    } else await btn("Focus current session").click();
    await pause(450);
    await capture("info");
    await key("Escape");
  });
  await step("extensions", async () => {
    await at(s);
    if (m) {
      await btn("Open code").click();
      await pause(500);
      await btn("More review actions").click();
      await btn("Open extensions").click();
    } else {
      await btn(/^New work tab/).click();
      await visible(
        p.locator("[role=option],[role^=menuitem]").filter({ hasText: /^Code/ }),
      ).click();
      await pause(650);
      await btn(/^(Open )?Extensions$/i).click();
    }
    await pause(1100);
    await capture("extensions");
  });
  if (!m)
    await step("review", async () => {
      await at(s);
      if (await btn(/^Code$/).isVisible()) await btn(/^Code$/).click();
      else {
        await btn(/^New work tab/).click();
        await visible(
          p.locator("[role=option],[role^=menuitem]").filter({ hasText: /^Code/ }),
        ).click();
      }
      await pause(650);
      if (await btn("Show the Navigator").isVisible()) await btn("Show the Navigator").click();
      await loc("[data-review-navigator-tab=files]").click();
      await btn(/^file$/).click();
      await pause(700);
      await loc("[data-review-delegate]").click();
      await pause(1500);
      await capture("review-start");
      await until(async () => (await N.cx("selection")).length, "review requested", 15000);
      const [result] = await N.cx("selection");
      assert.equal(result.failed, false);
      await until(async () => (await N.cx("snapshot")).length, "reviewed selected file", 23000);
      await until(
        async () => (await N.sum(result.answer.child)).call?.state === "finished",
        "review finished",
        18000,
      );
      await capture("review-result");
      return result;
    });
  await step("draft", async () => {
    await at(s);
    await u.type("save-local");
    await pause(500);
    if (m) await key("Control+s");
    else await btn(/^Save to Draft$/).click();
    await pause(850);
    await capture("saved");
    const panel = btn(/^(Expand drafts|Drafts ·)/i);
    if (await panel.isVisible()) await panel.click();
    await pause(450);
    await capture("drafts");
    assert((await N.api({ tag: "drafts", session: s })).items.some((x) => x.text === "save-local"));
  });
  await step("side", async () => {
    await at(s);
    await u.clear();
    await btn(/ask a side question|^side question/i).click();
    const box = visible(
      p.getByRole("dialog").locator("textarea,[contenteditable=true],input[type=text]"),
    );
    await box.fill("one question");
    await btn(/^Send$|^Ask$/i).click();
    await pause(2400);
    await capture("answered");
  });
  await step("pages", async () => {
    await at(s);
    await drawer();
    if (m) {
      await btn("row actions " + s).tap();
      await pause(500);
    } else {
      await loc('[data-desktop-item="' + s + '"]').focus();
      await key("s");
    }
    await p.getByRole("menuitem", { name: "Page view" }).click();
    await pause(750);
    await capture("pages");
  });
  for (const page of ["drafts", "pinned-docs", "evals"])
    await step(page, async () => {
      await u.load("#" + page);
      await pause(1400);
      await capture("route-" + page);
      await shot(page);
    });
  await step("clear", async () => {
    await at(s);
    await btn(/^Clear conversation/i).click();
    await pause(550);
    await capture("clear");
    await visible(
      p.getByRole("dialog").getByRole("button", { name: /^Clear|^Start fresh/ }),
    ).click();
    await pause(950);
    await capture("cleared");
  });
  record();
};
