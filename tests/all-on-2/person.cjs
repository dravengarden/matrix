// The test issuer lives only in a separate, disposable guest binary.
module.exports = async function person({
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
  approve,
}) {
  const { assert, pause, until } = U;
  const { step, capture, visible, btn, loc, key, record } = require("./steps.cjs")({
    p,
    shot,
    e,
    errors,
    OUT,
  });
  const drawer = async () => {
    if (m && (await btn(/^Open sessions$/).isVisible())) {
      await btn(/^Open sessions$/).tap();
      await pause(900);
    }
  };
  const options = async () => {
    await btn(m ? /^options/i : /Open session run configuration/i).click();
    await pause(650);
  };
  const send = async (text) => {
    await u.type(text);
    assert(await u.press(6000));
    await until(async () => (await N.ran(s)).includes(text), text, 18000);
  };
  const row = async (name) => {
    await drawer();
    if (m) {
      await btn(new RegExp("^row actions " + s + "$")).tap();
      await pause(450);
    } else {
      await loc('[data-desktop-item="' + s + '"]').focus();
      await key("s");
    }
    await visible(p.getByRole("menuitem", { name })).click();
    await pause(550);
  };
  await signedIn();
  p.setDefaultTimeout(15000);
  const s = await make("codex");
  await send("profile-one");
  await N.over(s);
  p.setDefaultTimeout(3800);
  const fresh = await step("visible sign-in", async () => {
    await approve();
    await pause(800);
    await at(s);
    await capture("signed-in");
  });
  if (!fresh) await at(s);
  const outage = "Zion is unavailable. Work continues without shared memory.";
  const notice = p
    .getByText(outage, { exact: false })
    .first()
    .waitFor({ timeout: 14000 })
    .then(
      () => true,
      () => false,
    );
  await step("tools", async () => {
    await options();
    const field = loc('[data-session-tools] input[aria-label="Memory tools"]');
    const before = await field.isChecked();
    if (!before) await field.click();
    await pause(750);
    const recall = loc('[data-session-tools] input[aria-label="Memory automatic recall"]');
    if (!(await recall.isChecked())) await recall.click();
    await pause(700);
    await capture("tools");

    const policy = await N.api({ session: s }, "/v1/session-tools");
    assert.equal(policy.rules?.memory_tools, true);
    assert.equal(policy.rules?.memory_recall, true);
    const summary = await N.sum(s);
    assert.equal(summary.memory_notice, outage);
    assert(await notice, "outage notice did not render");
    return summary.memory_notice;
  });
  await step("file-link", async () => {
    await at(s);
    await send("Read [the file](file)");
    await N.over(s, 12000);
    const link = visible(
      p.locator("[data-message-copy-role=assistant] a").filter({ hasText: "the file" }),
    );
    await link.click();
    await pause(1400);
    await capture("link");
    assert((await u.body()).includes("committed"));
  });
  await step("mode", async () => {
    await at(s);
    await options();
    if (m) {
      if (!(await btn(/^Full access$/).isVisible())) await options();
      await btn(/^Full access$/).click();
      await visible(p.getByRole("option", { name: /^Workspace access/ })).click();
    } else {
      await visible(p.locator("[data-config-option=mode]").getByText("Workspace access")).click();
      if (await btn(/^Apply/).isVisible()) await btn(/^Apply/).click();
    }
    await pause(650);
    await capture("mode");
    const again = btn(/apply and rebuild|confirm|^apply changes/i);
    if (await again.isVisible()) await again.click();
    await pause(750);
    await capture("mode-applied");
    return e.log.filter((r) => r.tag === "set_option").map((r) => [r.option, r.value]);
  });
  await step("reload", async () => {
    await at(s);
    if (m) {
      await options();
      await btn("Expand session actions").click();
      await btn("reload session from session settings").click();
    } else await btn(/^Reload session runtime/).click();
    await pause(450);
    await capture("reload");
    await visible(p.getByRole("dialog").getByRole("button", { name: /^Reload$/ })).click();
    await until(
      () => e.log.some((x) => x.tag === "hibernate" && x.reload === true),
      "reload command",
      6500,
    );
    await pause(1500);
    await capture("reloaded");
  });
  await step("ask", async () => {
    await at(s);
    await send("ask single");
    await pause(1300);
    await capture("question");
    const answers = p.locator('[role="radiogroup"] input[type="radio"]');
    if (m) await answers.nth(2).check();
    else {
      await answers.first().focus();
      await key("3");
      await pause(300);
      if (!(await answers.nth(2).isChecked())) await answers.nth(2).press("Space");
    }
    await pause(350);
    const done = btn(/^Submit|^Send answer|^Continue/);
    if (await done.isVisible()) await done.click();
    await N.over(s, 9000);
    return await N.cx("replies", s);
  });
  await step("replace", async () => {
    await at(s);
    await row(/^Replace or fork/);
    await pause(700);
    await capture("before-stage");
    await visible(p.getByRole("button", { name: /^Replace(?:$|\s)(?!or)/i })).click();
    await pause(800);
    await capture("staged");
    const confirm = btn(/^Confirm|^Apply and rebuild|^Replace session/);
    if (await confirm.isVisible()) await confirm.click();
    await pause(800);
    await capture("next");
    assert(e.paths.some((x) => x === "POST /v1/handoff"));
    assert(!/unavailable|nothing was sent|Check the selected agent/i.test(await u.body()));
    const before = await N.sum(s);
    assert(before.handoff_version > 0, "replacement was not staged");
    await u.type("continuation-one");
    assert(await u.press());
    await pause(3500);
    await capture("replaced");
    const arrivals = (await N.cx("prompts")).filter((x) => x.text === "continuation-one");
    assert.equal(arrivals.length, 1);
    assert.notEqual(arrivals[0].s, s);
    return arrivals;
  });
  await step("fork", async () => {
    await at(s);
    await row(/^Replace or fork/);
    await capture("copy");
    const start = e.log.length;
    await visible(p.getByRole("button", { name: /^Fork( to new session)?(?! with)/ })).click();
    await until(() => e.log.slice(start).some((x) => x.tag === "fork"), "fork", 6500);
    const child = e.log.slice(start).find((x) => x.tag === "fork").session;
    await until(async () => (await N.sum(child)).forked?.session === s, "fork stored", 8000);
    await capture("copied");
    return child;
  });
  await step("hibernate", async () => {
    await at(s);
    await row(/^Hibernate/);
    await capture("hibernate");
    const confirm = p.getByRole("dialog").getByRole("button", { name: /^Hibernate/ });
    if (await confirm.isVisible()) await confirm.click();
    await until(async () => (await N.sum(s)).worker?.state === "ended", "worker exit", 16000);
  });
  await step("trash", async () => {
    await row(/^Move to Trash/);
    await pause(550);
    await capture("trash");
    const yes = btn(/^Move to Trash|^Trash(?:$|\s+⌘)/i);
    if (await yes.isVisible()) await yes.click();
    await until(async () => (await N.sum(s)).trashed_ms, "trashed", 8000);
    if (m) await drawer();
    else {
      await btn(/^Navigator/).click();
      await capture("navigator");
      await visible(p.getByText("Trash", { exact: true })).click();
    }
    await btn(/^Trash actions$/).click();
    await capture("trash-actions");
    const empty = btn(/^Empty Trash/);
    if (await empty.isVisible()) {
      await empty.click();
      await pause(450);
      await capture("empty-preview");
      await key("Escape");
      await pause(550);
      if (!(await btn(/^Undo history$/).isVisible()) && (await btn(/^Trash actions$/).isVisible()))
        await btn(/^Trash actions$/).click();
    }
    await btn(/^Undo history$/).click();
    await pause(600);
    await capture("undo");
    await visible(
      p.locator("[data-undo-entry]").getByRole("button", { name: "Undo", exact: true }),
    ).click();
    await until(async () => !(await N.sum(s)).trashed_ms, "restored", 7500);
  });
  await step("signout", async () => {
    const second = await U.browser(eng === "chromium" ? "webkit" : "chromium", !m);
    try {
      await second.addCookies([
        {
          name: "__Host-session",
          value: "synthetic-second",
          url: e.url,
          secure: true,
          httpOnly: true,
        },
      ]);
      const check = async (ctx) =>
        (
          await ctx.request.get(e.url + "v1/me", { ignoreHTTPSErrors: true, maxRedirects: 0 })
        ).status();
      assert.equal(await check(second), 200);
      if (!fresh) await approve();
      else await u.load();
      await pause(1400);
      await drawer();
      await (m
        ? p.getByRole("button", { name: "Settings", exact: true }).last()
        : loc("[data-desktop-global-action=settings]")
      ).click();
      await loc(
        m ? "[data-mobile-settings-route=account]" : '[data-settings-section="10"]',
      ).click();
      if (!m) await btn(/^Sign out$/i).click();
      await pause(700);
      await capture("signout");
      await btn(/^Sign out all Matrix sessions/i).click();
      await pause(500);
      await capture("confirm");
      if (!m) await btn(/^Sign out everywhere/).click();
      await until(
        async () => (await check(c)) === 401 && (await check(second)) === 401,
        "grants revoked",
        8500,
      );
    } finally {
      await second.close();
    }
  });
  record();
};
