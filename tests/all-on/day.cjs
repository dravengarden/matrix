// Run in the offline Playwright guest with its synthetic provider and test issuer.
module.exports = async ({
  N,
  U,
  u,
  c,
  e,
  p,
  at,
  shot,
  oid,
  signedIn,
  make,
  type,
  approve,
  errors,
  eng,
  m,
  OUT,
}) => {
  const { assert, until, pause } = U;
  const fs = require("node:fs");
  const results = [],
    expected = [],
    timings = [],
    samples = {},
    census = {};
  const step = async (name, body) => {
    const start = performance.now();
    const before = errors.length;
    let error;
    try {
      await body();
    } catch (x) {
      error = String(x.stack ?? x).slice(0, 450);
    }
    const row = {
      name,
      console: errors.length - before,
      ms: Math.round(performance.now() - start),
      error,
    };
    if (error && F)
      console.log(
        "STATE",
        name,
        JSON.stringify((await N.hist(F).catch(() => ({}))).items?.slice(-2) ?? []).slice(0, 420),
      );
    if (error) console.log("CALLS", JSON.stringify(await N.ctl("calls-state").catch(String)));
    results.push(row);
    console.log("STEP", JSON.stringify(row));
    fs.writeFileSync(OUT + "/steps.json", JSON.stringify(results));
  };
  const api = async (q, path) => {
    const start = performance.now();
    try {
      for (let n = 0; ; n++) {
        try {
          return await N.api(q, path);
        } catch (x) {
          if (
            n === 2 ||
            !["/v1/tree", "/v1/file", "/v1/changes", "/v1/repository/log"].includes(path) ||
            !x.message.startsWith("429 ")
          )
            throw x;
          console.log("READ BUSY", path);
          await pause(400 * (n + 1));
        }
      }
    } finally {
      timings.push([path ?? q.tag, Math.round(performance.now() - start)]);
    }
  };
  const page = (url, body, method = body ? "POST" : "GET") =>
    p.evaluate(
      async ([url, body, method]) => {
        const r = await fetch(url, {
          method,
          headers: { "content-type": "application/json" },
          body: JSON.stringify(body),
        });
        const text = await r.text();
        if (!r.ok) throw Error(url + " " + r.status + " " + text.slice(0, 120));
        return text ? JSON.parse(text) : null;
      },
      [url, body, method],
    );
  const expect = (s, text) => expected.push([s, text]);
  const delivered = async (s, text) => {
    await until(async () => (await N.ran(s)).some((t) => t.includes(text)), text, 18000);
    await N.over(s);
  };
  const say = async (s, text, extra) => {
    expect(s, text);
    await api({ tag: "prompt", session: s, text, operation: oid(), ...extra });
    await delivered(s, text);
  };
  let F, G, second;
  await step("sign in", async () => {
    await signedIn();
    await u.load();
    await p.waitForFunction(() => window.matrixNewAccess === "ready");
    await shot("home");
  });
  await step("folder", async () => {
    const r = await api(
      {
        operation: oid(),
        change: { tag: "create", id: "work", name: "Work", defaults: [{ field: "project" }] },
      },
      "/v1/folders",
    );
    assert.equal(r.folders[0].name, "Work");
  });
  await step("create and prompt", async () => {
    F = await make("codex");
    expect(F, "morning-one");
    await type("morning-one");
    await delivered(F, "morning-one");
    await shot("prompt");
  });
  if (!F)
    await step("create via service", async () => {
      F = await N.mk("codex", "morning-api");
      expect(F, "morning-api");
      await delivered(F, "morning-api");
      await at(F);
    });
  const post = (tag, more) => api({ tag, session: F, operation: oid(), ...more });
  const legacy = (path, body, method) => page("/api/sessions/" + F + "/" + path, body, method);
  await step("second device", async () => {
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
    q.on("pageerror", (x) => errors.push(String(x)));
    q.on("console", (x) => {
      if (x.type() === "error") errors.push(x.text());
    });
    await q.goto(e.url + "?session=" + F);
    await q.waitForFunction(() => window.matrixNewAccess === "ready", null, { timeout: 40000 });
    await q.waitForFunction(() => document.body.innerText.includes("morning-"), null, {
      timeout: 30000,
    });
    await q.screenshot({ path: OUT + "/other.png" });
  });
  await step("steer", async () => {
    expect(F, "hang steer-one");
    await post("prompt", { text: "hang steer-one" });
    await until(async () => (await N.ran(F)).includes("hang steer-one"), "turn", 30000);
    try {
      const opt = await until(async () => {
        const v = await legacy("delivery-options");
        return v.steer && v.target;
      }, "target");
      const operation = oid();
      const r = await legacy("prompt", {
        operation,
        delivery: "current_turn",
        target: opt,
        text: "guide-one",
        content: [],
      });
      assert.equal(r.status, "pending");
      await until(
        async () => (await legacy("delivery/" + operation)).status === "injected",
        "proof",
      );
      assert.deepEqual(
        (await N.cx("steers", F)).map((r) => r.text),
        ["guide-one"],
      );
    } finally {
      await post("stop", { prompt: (await N.last(F)).prompt });
      await N.over(F);
    }
  });
  await step("pause queue draft", async () => {
    await post("pause", { paused: true });
    expect(F, "queue-one");
    await post("prompt", { text: "queue-one" });
    await post("save_draft", { text: "draft-one" });
    await pause(500);
    assert(!(await N.ran(F)).includes("queue-one"));
    assert.equal((await api({ tag: "drafts", session: F })).items[0].text, "draft-one");
    await post("pause", { paused: false });
    await delivered(F, "queue-one");
  });
  for (const [option, value] of [
    ["model", "gpt-6.3-astra"],
    ["mode", "workspace-write"],
  ])
    await step(option, async () => {
      await post("set_option", { option, value });
      await say(F, option + "-one");
    });
  const cut = async (n) => {
    samples["before" + n] = await N.ctl("memory");
    console.log("BEFORE CUT", n, JSON.stringify(samples["before" + n]));
    await pause(2200);
    await N.ctl("cut/service");
    await N.ctl("cut/machine");
    await pause(1600);
    await until(async () => !!(await N.sum(F)).session, "reconnect", 60000);
    await say(F, "after-cut-" + n);
    // A service receipt can arrive before the browser has restored its watch.
    await Promise.all([p, second.pages()[0]].map((view) =>
      view.waitForFunction((id) => window.matrixRepository?.(id) === true, F, { timeout: 40000, polling: 500 }),
    ));
    assert.equal((await api({ tag: "drafts", session: F })).items[0].text, "draft-one");
    samples["after" + n] = await N.ctl("memory");
    console.log("RSS", n, JSON.stringify(samples["after" + n]));
  };
  await step("Antigravity hold", async () => {
    G = await N.mk("antigravity", "hello-google", { model: "gemini-4-neon" });
    await N.over(G, 25000).catch(async (x) => {
      console.log("GOOGLE STATE", JSON.stringify(await N.hist(G)).slice(-1000));
      throw x;
    });
    await N.say(G, "fail 429");
    await until(async () => (await N.account({ tag: "status" })).holds.length, "held", 40000);
    await N.say(G, "must-wait").catch((x) => console.log("HOLD", String(x).slice(0, 100)));
    await pause(1000);
    assert(!(await N.prompts(G)).includes("must-wait"));
  });
  await step("restart 1", () => cut(1));
  await step("create with context", async () => {
    const s = await N.mk("codex", "linked-one", { sources: [F] });
    expect(s, "linked-one");
    await delivered(s, "linked-one");
    await api({ tag: "hibernate", session: s, operation: oid() });
  });
  await step("files", async () => {
    const { entries } = await api({ session: F, path: "" }, "/v1/tree");
    assert(entries.some((x) => x.name === "file"));
    assert.equal((await api({ session: F, path: "file" }, "/v1/file")).text, "committed");
  });
  await step("changes", async () => {
    assert(Array.isArray((await api({ session: F, base: false }, "/v1/changes")).entries));
  });
  await step("documents", async () => {
    const { events } = await api({ session: F, limit: 128 }, "/v1/transcript");
    const event = events.find(
      (x) => x.frame.includes("agent_message_chunk") && x.frame.includes("morning-"),
    );
    assert(event);
    const pin = await api({ session: F, first: event.position, last: event.position }, "/v1/pins");
    assert((await api({ trashed: false }, "/v1/documents")).docs.some((x) => x.id === pin.doc.id));
  });
  const limits = { per_turn: 4, targets: ["codex"], memory_tools: false, memory_recall: false };
  const policy = (session, change) => api({ session, change }, "/v1/session-tools");
  const checkLimits = async (session) => {
    assert.deepEqual((await policy(session)).rules, limits);
    console.log("LIMITS", session, JSON.stringify(limits));
  };
  await step("fork", async () => {
    const original = await policy(F);
    await policy(F, { ...original, rules: limits });
    await checkLimits(F);
    const x = await legacy("fork", { operation: oid() });
    assert(x.session_id);
    await checkLimits(x.session_id);
    await say(x.session_id, "fork-one");
    await api({ tag: "hibernate", session: x.session_id, operation: oid() });
  });
  await step("selection review", async () => {
    const { session_id: s } = await legacy("fork", { operation: oid(), latest_completed: true });
    const prompt =
      "Review this code for concrete defects. Start a Matrix review focused on this file.\n\n" +
      String.fromCharCode(96) +
      "file" +
      String.fromCharCode(96) +
      "\ncommitted";
    await say(s, prompt);
    const answer = (await N.cx("selection"))[0];
    console.log("SELECTION", JSON.stringify(answer).slice(0, 200));
    assert.equal(answer.failed, false);
    expect(answer.answer.child, "Inspect the first line");
    expect(s, answer.answer.call);
    await until(async () => (await N.cx("snapshot")).length, "snapshot", 30000);
    await until(
      async () => (await N.sum(answer.answer.child)).call.state === "finished",
      "review result",
    );
    await until(async () => (await N.ran(s)).some((t) => t.includes(answer.answer.call)), "notice");
    await until(async () => (await N.sum(s)).activity === "idle", "review notice finished");
    await N.over(s, 12000).catch(async (x) => {
      console.log("SELECTION OUTCOME", JSON.stringify(await N.last(s)).slice(0, 420));
      throw x;
    });
    await api({ tag: "hibernate", session: s, operation: oid() });
  });
  await step("replace", async () => {
    const a = (await page("/v1/projects")).accounts.find((x) => x.provider === "codex").scope;
    const initial = await legacy("context");
    const next_agent = {
      agent_id: "service:codex:" + a,
      agent_revision: 1,
      machine_id: "fixture",
      runtime_machine_id: "fixture",
      cwd: "demo",
      inherit_settings: true,
    };
    const change = await legacy(
      "context",
      { revision: initial.revision, next_agent, sources: [F] },
      "PUT",
    );
    const req = {
      operation: oid(),
      revision: change.revision,
      text: "continuation-one",
      content: [],
    };
    const x = await legacy("context/send", req);
    assert.equal(x.state, "accepted");
    await checkLimits(x.session_id);
    expect(x.session_id, req.text);
    await delivered(x.session_id, req.text);
    await legacy("continue-here", {});
    await api({ tag: "hibernate", session: x.session_id, operation: oid() });
  });
  await step("reload", async () => {
    await legacy("reload", undefined, "POST");
    await pause(3000);
    await say(F, "reload-one");
  });
  await step("restart 2", () => cut(2));
  await step("call stop clear", async () => {
    await say(F, "call codex hang child-one");
    const x = await until(
      async () => (await api({ tag: "list" })).sessions.find((x) => x.call?.purpose === "task"),
      "child",
      30000,
    );
    expect(x.session, "hang child-one");
    await until(async () => (await N.ran(x.session)).length, "child started", 40000);
    await until(async () => (await N.last(x.session)).state.tag === "running", "confirmed running");
    await legacy("calls/" + x.call.id + "/cancel", undefined, "POST");
    await until(async () => (await N.sum(x.session)).call.state === "stopped", "confirmed stopped");
    console.log("STOPPED", JSON.stringify((await N.sum(x.session)).call));
    expect(F, x.call.id);
    await until(
      async () => (await N.ran(F)).some((t) => t.includes(x.call.id)),
      "stop notice",
      45000,
    );
    await N.over(F, 15000);
    await until(async () => (await N.sum(F)).activity === "idle", "parent idle");
    const hidden = await legacy("calls/dismiss", { call_ids: [x.call.id], dismissed: true });
    assert.deepEqual(hidden.call_ids, [x.call.id]);
  });
  await step("commit review", async () => {
    const log = await api({ session: F }, "/v1/repository/log");
    console.log("COMMITS", JSON.stringify(log).slice(0, 300));
    const request = {
      purpose: "review",
      provider: "codex",
      title: "Check",
      text: "commit-one",
      base: log.commits[1].oid,
      commit: log.commits[0].oid,
    };
    const r = await api({ session: F, operation: oid(), request }, "/v1/reviews");
    console.log("REVIEW", JSON.stringify(r).slice(0, 250));
    expect(r.child, "commit-one");
    expect(F, r.call);
    await N.over(r.child);
    await until(
      async () => (await N.ran(F)).some((t) => t.includes(r.call)),
      "review notice",
      45000,
    );
    await until(async () => (await N.sum(F)).activity === "idle", "idle following notice");
  });
  await step("attachment", async () => {
    const s = F;
    const part = await p.evaluate(async (s) => {
      const bytes = new TextEncoder().encode("sample text");
      const digest = Array.from(new Uint8Array(await crypto.subtle.digest("SHA-256", bytes)), (b) =>
        b.toString(16).padStart(2, "0"),
      ).join("");
      const r = await fetch("/v1/uploads/" + digest, {
        method: "PUT",
        headers: { "content-type": "text/plain", "matrix-session": s },
        body: bytes,
      });
      if (!r.ok) throw Error(r.status + " " + (await r.text()));
      return { type: "file", digest, name: "sample.txt" };
    }, s);
    await say(s, "attachment-one", { content: [part] });
  });
  await step("hibernate", async () => {
    await post("hibernate");
    await until(async () => (await N.sum(F)).worker?.state === "ended", "exit", 30000);
  });
  await step("settings panel", async () => {
    const visit = (tab) =>
      p.evaluate(
        (tab) =>
          window.dispatchEvent(new CustomEvent("cowboy:open-app-settings", { detail: { tab } })),
        tab,
      );
    const check = (regex) =>
      p.getByText(regex).filter({ visible: true }).first().waitFor({ timeout: 12000 });
    await visit("experiments");
    await check(/No experiments configured yet/);
    await visit("upgrades");
    await check(/Service sha256:/);
    await visit("logs");
    await check(/Diagnostic logs have/);
    await visit("account");
    if (!m)
      await p
        .getByText(/^Session capacity$/)
        .filter({ visible: true })
        .first()
        .click();
    await check(/places in use/);
    const grants = await page("/api/auth/sessions");
    assert.equal(grants.sessions.length, 2);
    assert.equal(grants.sessions.filter((s) => s.current).length, 1);
    await shot("settings");
  });
  await step("agents", async () => {
    assert((await page("/api/agents")).agents.length);
  });
  for (const name of [
    "skills",
    "translation",
    "about",
    "providers",
    "machines",
    "capacity",
    "usage",
    "security",
    "maintenance",
    "upgrades",
    "observability",
    "evals",
    "experiments",
  ])
    await step("settings " + name, () => page("/v1/settings/" + name));
  await step("trash", async () => {
    await post("trash");
    assert((await N.sum(F)).trashed_ms);
  });
  await step("counts", async () => {
    const rows = await N.cx("prompts");
    console.log("PROMPTS", JSON.stringify(rows.map((r) => r.text.slice(-90))));
    console.log("GOOGLE", JSON.stringify(await N.prompts(G)));
    Object.assign(
      census,
      require("./census.cjs")(rows, expected, await N.prompts(G), await N.cx("steers", F)),
    );
    console.log("COUNT", JSON.stringify(census));
    assert(rows.some((r) => r.text.includes("sample text") && r.text.includes("attachment-one")));
    console.log("FINAL CALLS", JSON.stringify(await N.ctl("calls-state")));
    assert((await N.account({ tag: "status" })).holds.some((h) => h.group === "gemini"));
  });
  samples.end = await N.ctl("memory");
  console.log("MEASURE", JSON.stringify({ timings, ...samples.end }));
  await step("logout requires fresh approval", async () => {
    const status = await p.evaluate(
      async () => (await fetch("/auth/sign-out-all", { method: "POST" })).status,
    );
    assert.equal(status, 428);
    assert.equal(
      await second.pages()[0].evaluate(async () => (await fetch("/v1/projects")).status),
      200,
    );
  });
  let revoking;
  if (approve)
    await step("fresh sign in and sign out everywhere", async () => {
      await approve();
      const grants = await page("/api/auth/sessions");
      assert(grants.sessions.length >= 2);
      revoking = e.bad.length;
      const status = await p.evaluate(
        async () => (await fetch("/auth/sign-out-all", { method: "POST" })).status,
      );
      assert.equal(status, 204);
      for (const browser of [c, second]) {
        const r = await browser.request.get(e.url + "v1/me", {
          ignoreHTTPSErrors: true,
          maxRedirects: 0,
        });
        assert.equal(r.status(), 401);
      }
    });
  await second?.close();
  const observations = {
    results,
    errors,
    http: e.bad,
    activityConflicts: e.conflicts,
    revoking,
    direct: N.refusals,
    timings,
    samples,
    census,
  };
  fs.writeFileSync(OUT + "/observations.json", JSON.stringify(observations, null, 2));
  console.log(
    "ERRORS",
    JSON.stringify({
      errors: [...new Set(errors)],
      http: [...new Set(e.bad.map(String))],
      direct: N.refusals,
    }),
  );
  const conflicts = e.bad.filter(([code, , path]) => code === 409 && path === "/v1/activity");
  const stale = conflicts.length === e.conflicts.length &&
    e.conflicts.every(({session, worker, start}) =>
      session === F && (worker === "ended" || worker === "ending" ||
        (worker === undefined && start === "starting")),
    );
  const unexpected = e.bad.filter(
    ([code, , path], index) =>
      !(stale && code === 409 && path === "/v1/activity") &&
      !(code === 428 && path === "/auth/sign-out-all") &&
      !(code === 401 && revoking !== undefined && index >= revoking && path.startsWith("/v1/")),
  );
  if (unexpected.length || N.refusals.some(([code]) => code !== 429))
    throw Error("unexpected HTTP refusal, see observations");
  if (results.some((r) => r.error)) throw Error("day incomplete");
};
