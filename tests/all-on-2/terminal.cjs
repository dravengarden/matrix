module.exports = async ({ N, U, c, p, at, m, OUT, e }) => {
  const { pause, until, assert } = U;
  // Same TLS proxy as the rehearsal, with support for WebSocket upgrades.
  e.s.on("upgrade", (q, client, head) => {
    if (!q.url.startsWith("/v1/terminal/")) return client.destroy();
    const h = { ...q.headers, host: e.o.name };
    if (h.origin) h.origin = h.origin.replace(/localhost:\d+/, e.o.name);
    const server = require("http").request({
      host: "127.0.0.1",
      port: N.port,
      path: q.url,
      headers: h,
    });
    server.on("response", (r) => {
      console.log("refused upgrade", r.statusCode);
      client.end("HTTP/1.1 " + r.statusCode + " Forbidden\r\nConnection: close\r\n\r\n");
      r.resume();
    });
    server.on("error", () => client.destroy());
    server.on("upgrade", (r, socket, left) => {
      client.write(
        "HTTP/1.1 101 Switching Protocols\r\n" +
          Object.entries(r.headers)
            .map(([k, v]) => k + ": " + v)
            .join("\r\n") +
          "\r\n\r\n",
      );
      socket.on("error", () => client.destroy());
      client.on("error", () => socket.destroy());
      if (head.length) socket.write(head);
      if (left.length) client.write(left);
      client.pipe(socket).pipe(client);
    });
    server.end();
  });
  const s = await N.mk("codex", "say hello");
  await N.over(s);
  const url = e.url + "v1/terminal#" + s;
  const running = () =>
    require("child_process")
      .execFileSync(
        "/run/current-system/sw/bin/systemctl",
        [
          "--user",
          "list-units",
          "--no-legend",
          "--no-pager",
          "--state=running",
          "matrix-terminal.service",
        ],
        { encoding: "utf8" },
      )
      .includes("matrix-terminal.service");
  // A stopped main PID alone says nothing about descendants.
  let group;
  function populated() {
    if (!group) return false;
    try {
      return require("node:fs").readFileSync(group, "utf8").includes("populated 1");
    } catch (error) {
      if (error.code === "ENOENT") return false;
      throw error;
    }
  }
  const gone = () => until(() => !running() && !populated(), "unit and descendants ended", 16000);
  await p.goto(url);
  await p.locator("#open").click();
  await p.getByText(/Unavailable/).waitFor();
  assert(!running());
  console.log("STALE refused");
  const get = (path) =>
    c.request.get(new URL(path, e.url).href, { maxRedirects: 0, ignoreHTTPSErrors: true });
  await p.goto("about:blank");
  assert.equal((await get("/auth/sign-in")).status(), 303);
  const callback = await N.ctl("test-approval");
  assert(callback.path.startsWith("/auth/callback?"));
  assert.equal((await get(callback.path)).status(), 303);
  console.log("CONFIRMED");
  await at(s);
  let t = p;
  if (!m) {
    console.log(
      "OFFER",
      await p.evaluate(async () => (await (await fetch("/v1/projects")).json()).terminal),
    );
    const pop = c.waitForEvent("page");
    await p.keyboard.press("Control+Shift+Y");
    t = await pop;
    await t.waitForLoadState();
  } else await p.goto(url);
  assert.equal(await t.locator("#session").inputValue(), s);
  const status = () => t.locator("#status").innerText();
  const show = () => t.locator("pre").innerText();
  const snap = (name) => t.screenshot({ path: OUT + "/" + name + ".png" });
  const start = async () => {
    await t.locator("#open").click();
    await until(async () => (await status()) === "Connected", "terminal open", 10000).catch(
      async (x) => {
        console.log("OPEN FAILED", await status(), running());
        throw x;
      },
    );
    assert(running());
    const path = require("node:child_process")
      .execFileSync(
        "/run/current-system/sw/bin/systemctl",
        ["--user", "show", "--property=ControlGroup", "--value", "matrix-terminal.service"],
        { encoding: "utf8" },
      )
      .trim();
    assert(path.endsWith("/matrixterminal.slice/matrix-terminal.service"));
    group = "/sys/fs/cgroup" + path + "/cgroup.events";
    assert(populated());
    console.log("CONNECTED");
  };
  const send = async (line) => {
    await t.locator("#line").fill(line);
    await t.getByText("Send", { exact: true }).click();
  };
  await start();
  const another = await c.newPage();
  await another.goto(url);
  await another.locator("#open").click();
  await another.getByText(/Unavailable/).waitFor();
  await another.close();
  assert(populated());
  console.log("SECOND refused");
  await send(
    'test -t 0 && test "$PWD" = /work && test ! -e /home && test ! -e /run/user && test ! -e /etc && test ! -e /sys && test -z "$DBUS_SESSION_BUS_ADDRESS" && echo PRIVATE$((6*7))',
  );
  await until(async () => (await show()).includes("PRIVATE42"), "private PTY").catch(async (x) => {
    console.log("PTY isolation failed");
    throw x;
  });
  await send("echo hello > note; cat note; sleep 60 & wait");
  await until(async () => (await show()).includes("\nhello"), "output");
  await snap("connected");
  await t.locator("#interrupt").click();
  await send("echo INTERRUPT$((2+3))");
  await until(async () => (await show()).includes("INTERRUPT5"), "interrupted");
  await t.locator("#end").click();
  await gone();
  await until(async () => (await status()) === "Ended", "end");
  assert.equal(await show(), "");
  console.log("ENDED");
  await start();
  await send("test ! -e note && echo EMPTY$((9+1))");
  await until(async () => (await show()).includes("EMPTY10"), "fresh folder");
  await t.reload();
  await gone();
  assert.equal(await show(), "");
  console.log("RELOAD closed");
  await start();
  if (m) {
    await send("sleep 100 & echo CUT$((1+1))");
    await until(async () => (await show()).includes("CUT2"), "running before service cut");
    await N.ctl("cut/service-kill");
    await gone();
    await until(async () => (await show()) === "", "clear after service restart");
    await t.locator("#open").click();
    await t.getByText(/Unavailable/).waitFor();
    assert(!running());
    console.log("RESTART ended the group and invalidated confirmation");
    return;
  }
  await send("sleep 100 & echo LOGOUT$((4+5))");
  await until(async () => (await show()).includes("LOGOUT9"), "running before sign-out");
  await pause(150);
  const reply = await t.evaluate(() =>
    fetch("/auth/sign-out", { method: "POST" }).then((r) => r.status),
  );
  console.log("SIGNOUT", reply);
  assert.equal(reply, 204);
  await until(() => !running() && !populated(), "release on revocation before 10s watchdog", 4000);
  await until(async () => (await show()) === "", "display cleared");
  console.log("SIGNOUT closed");
  await snap("closed");
};
