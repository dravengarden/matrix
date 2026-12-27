import { createHash, X509Certificate } from "node:crypto";
// Run the probe's own two-server fixture in a private temporary directory.
// Only the test server gets controls. The adapter, GUI and worker are unchanged.
import assert from "node:assert/strict";
import { execFileSync, spawn, type ChildProcess } from "node:child_process";
import { once } from "node:events";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { createInterface } from "node:readline";

const hooks = `
    if (pathname.startsWith("/api/") && !pathname.startsWith("/api/telemetry/")) {
      const body = request.method === "POST" ? await request.clone().text() : "";
      console.log("ROUTE " + JSON.stringify([pathname + new URL(request.url).search, body]));
    }
    if (pathname === "/api/auth/browser/challenge" && !oldAway) return Response.json({epoch:"fixture", server_time_ms:Date.now()});
    if (pathname === "/sw.js") return new Response(Bun.file(!signedOut && !updated && process.env.OLD_WORKER || dist+"/sw.js"), {headers:{"content-type":"text/javascript"}});
    if (pathname === "/fixture/access") {
      signedOut = (await request.text()) === "out";
      updated ||= signedOut;
      for (const end of ends) end();
      return new Response("ok");
    }
    if (pathname === "/auth/sign-in") {
      console.log("SIGN-IN");
      return new Response("fixture sign-in reached");
    }
    if (signedOut && pathname.startsWith("/v1/")) return new Response(null, {status:401});
    if (pathname === "/v1/me") return newAway ? gone() : Response.json({person:"fixture-person",expires_ms:Date.now()+600000});
`;

async function fixture(dir: string): Promise<string> {
  const root = resolve(import.meta.dirname, "../fixture");
  const original = await readFile(join(root, "serve.ts"), "utf8");
  const anchor = 'if (pathname === "/fixture/away")';
  assert.equal(original.split(anchor).length, 2);
  const script = original
    .replace(
      "setTimeout(() => void work(session), 100);",
      `setTimeout(() => void work(session), 100);
      if (asked["text"] === "T1 new first") {
        console.log("LOST " + asked["operation"]);
        return new Response(null, {status:502});
      }`,
    )
    .replace('"Answered by the old server."', '"Old receipt " + asked["text"]')
    .replace("answer.match(/", '(answer + "\\n\\nNew receipt " + open.text).match(/')
    .replace(
      "const adapter = await built.outputs[0]?.text();",
      "const adapter = process.env.ADAPTER ? await Bun.file(process.env.ADAPTER).text() : await built.outputs[0]?.text();",
    )
    .replace(
      "const server = Bun.serve({",
      `const server = Bun.serve({tls:{key:Bun.file(${JSON.stringify(join(dir, "key"))}),cert:Bun.file(${JSON.stringify(join(dir, "cert"))})},`,
    )
    .replace(
      '"../../crates/service/contract.generated.ts"',
      JSON.stringify(
        process.env["CONTRACT"] ?? resolve(root, "../../crates/service/contract.generated.ts"),
      ),
    )
    .replaceAll("import.meta.dir", JSON.stringify(root))
    .replace(
      "let newAway = false;",
      "let newAway = false; let signedOut = false; let updated = false;",
    )
    .replace(anchor, hooks + anchor)
    .replace("<head><script src=", '<head><script src="/device-proof.js"></script><script src=');
  const file = join(dir, "serve.ts");
  if (process.env["ADAPTER"] !== undefined) {
    await writeFile(file, script);
  } else {
    const html = await readFile(join(process.env["DIST"] ?? "", "index.html"), "utf8");
    assert(html.includes('data-old="on"'), "expected assembled dual-service page");
    assert(script.includes("const page = "));
    await writeFile(
      file,
      script.replace(
        /^const page = .*$/m,
        'const page = await Bun.file(dist + "/index.html").text();',
      ),
    );
  }
  return file;
}

export async function withProbe(
  test: (url: string, log: string[], pin: string) => Promise<void>,
): Promise<void> {
  const { DIST, SERVICE } = process.env;
  assert(DIST !== undefined && DIST !== "" && SERVICE !== undefined && SERVICE !== "");
  const dir = await mkdtemp(join(tmpdir(), "matrix-gui-"));
  const children: ChildProcess[] = [];
  const log: string[] = [];
  async function start(program: string, args: string[], pattern: RegExp): Promise<string> {
    const child = spawn(program, args, {
      env: { ...process.env, OLD: "on", PORT: "0" },
      stdio: ["ignore", "pipe", "inherit"],
    });
    children.push(child);
    const output = createInterface({ input: child.stdout });
    const ready = new Promise<string>((ok, fail) => {
      output.on("line", (line: string) => {
        if (pattern.test(line)) ok(line);
        else log.push(line);
      });
      child.once("error", fail);
      child.once("exit", () => fail(new Error("fixture stopped")));
    });
    return await ready;
  }
  try {
    execFileSync(
      "openssl",
      [
        "req",
        "-x509",
        "-newkey",
        "rsa:2048",
        "-nodes",
        "-days",
        "1",
        "-subj",
        "/CN=127.0.0.1",
        "-addext",
        "subjectAltName=IP:127.0.0.1",
        "-keyout",
        "key",
        "-out",
        "cert",
      ],
      { cwd: dir, stdio: "ignore" },
    );
    const address = await start(SERVICE, ["--fake-person", "codex"], /^127\.0\.0\.1:\d+$/);
    const url = await start(
      "bun",
      [await fixture(dir), DIST, address],
      /^https:\/\/127\.0\.0\.1:\d+\/$/,
    );
    const cert = new X509Certificate(await readFile(join(dir, "cert")));
    const pin = createHash("sha256")
      .update(cert.publicKey.export({ format: "der", type: "spki" }))
      .digest("base64");
    await test(url, log, pin);
  } finally {
    for (const child of children.reverse()) {
      if (child.exitCode === null && child.signalCode === null && child.kill())
        await once(child, "exit");
    }
    await rm(dir, { recursive: true, force: true });
  }
}
