// Runs the signed Codex collector's document translation with a real Codex
// binary against a local HTTPS mock of the subscription backend, and checks
// that only the translation reaches the model: no tools, no injected context,
// no optional backend request before the turn.
//
//   just codex-translate-contract /path/to/codex [--write]
//
// The recipe has no network but loopback, and the credential is a fixture.
// `--write` records the verified Codex version in
// contracts/codex-translate-request.json; the collector tests fail while the
// Plugin pins another version, so an upgrade has to run this again.
import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { formatBatchPrompt, TRANSLATION_SYSTEM_PROMPT } from "../plugins/codex/collector/index.js";
import contract from "../contracts/codex-translate-request.json" with { type: "json" };

interface ModelRequest {
  model: string;
  generate?: boolean;
  instructions?: string;
  tools?: unknown[];
  input: { type: string; role?: string; content?: { text?: string }[] }[];
}

const BLOCKS = [
  { id: "b0", en_markdown: "The adapter MUST NOT write." },
  { id: "b1", en_markdown: "See `auth.json`." },
];
const TRANSLATED = { b0: "适配器 MUST NOT 写入。", b1: "见 `auth.json`。" };
const COLLECTOR = new URL("../plugins/codex/collector/index.js", import.meta.url).pathname;

function run(command: string[]) {
  const done = Bun.spawnSync(command, { stdout: "pipe", stderr: "pipe" });
  assert.equal(done.exitCode, 0, `${command.join(" ")}: ${done.stderr.toString()}`);
  return done.stdout.toString().trim();
}

/** A CA and a loopback server certificate: Codex only routes to HTTPS. */
function certificates(dir: string) {
  const path = (name: string) => join(dir, name);
  const key = ["-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1", "-nodes"];
  writeFileSync(
    path("ext"),
    "subjectAltName=IP:127.0.0.1\nbasicConstraints=critical,CA:FALSE\nextendedKeyUsage=serverAuth\n",
  );
  const ca = ["-keyout", path("ca.key"), "-out", path("ca.pem"), "-days", "2", "-subj", "/CN=mock"];
  run(["openssl", "req", "-x509", ...key, ...ca]);
  const leaf = ["-keyout", path("key.pem"), "-out", path("csr"), "-subj", "/CN=127.0.0.1"];
  run(["openssl", "req", ...key, ...leaf]);
  const sign = ["-CA", path("ca.pem"), "-CAkey", path("ca.key"), "-CAcreateserial", "-days", "2"];
  const files = ["-in", path("csr"), "-extfile", path("ext"), "-out", path("cert.pem")];
  run(["openssl", "x509", "-req", ...files, ...sign]);
  return { ca: path("ca.pem"), cert: path("cert.pem"), key: path("key.pem") };
}

function answer() {
  const text = JSON.stringify({
    translations: Object.entries(TRANSLATED).map(([id, translated_md]) => ({ id, translated_md })),
  });
  const content = [{ type: "output_text", text, annotations: [] }];
  const item = { type: "message", id: "m1", role: "assistant", status: "completed", content };
  const usage = {
    input_tokens: 100,
    input_tokens_details: { cached_tokens: 0 },
    output_tokens: 20,
    output_tokens_details: { reasoning_tokens: 0 },
    total_tokens: 120,
  };
  return [
    { type: "response.created", response: { id: "r1" } },
    { type: "response.output_item.done", output_index: 0, item },
    { type: "response.completed", response: { id: "r1", usage } },
  ];
}

const ACCOUNTS = {
  accounts: [
    {
      id: "acct-fixture",
      can_access_with_session: true,
      plan_type: "pro",
      workspace_backend_origin: "NO_CONSTRAINT",
      account_routing_override: "NO_CONSTRAINT",
      structure: "personal",
    },
  ],
  default_account_id: "acct-fixture",
};

function backend(tls: { cert: string; key: string }, rejected: boolean) {
  const paths: string[] = [];
  const requests: { bytes: number; body: ModelRequest }[] = [];
  const server = Bun.serve({
    hostname: "127.0.0.1",
    port: 0,
    tls: { cert: Bun.file(tls.cert), key: Bun.file(tls.key) },
    websocket: {
      message(socket, raw) {
        const text = raw.toString();
        requests.push({ bytes: text.length, body: JSON.parse(text) as ModelRequest });
        for (const event of answer()) socket.send(JSON.stringify(event));
      },
    },
    fetch(request, self) {
      const { pathname } = new URL(request.url);
      paths.push(pathname);
      if (pathname.endsWith("/accounts/check")) return Response.json(ACCOUNTS);
      if (rejected) return new Response("{}", { status: 401 });
      if (request.headers.get("upgrade") === "websocket" && self.upgrade(request)) return undefined;
      // The models endpoint included: Codex falls back to its bundled catalog.
      return new Response("{}", { status: 404 });
    },
  });
  return { server, paths, requests };
}

/** A ChatGPT sign-in that is valid nowhere. */
function fixtureHome(dir: string, base: string) {
  const codex = join(dir, ".codex");
  mkdirSync(codex, { recursive: true });
  const part = (value: unknown) => Buffer.from(JSON.stringify(value)).toString("base64url");
  const claims = {
    exp: Math.floor(Date.now() / 1000) + 864_000,
    "https://api.openai.com/auth": {
      chatgpt_plan_type: "pro",
      chatgpt_account_id: "acct-fixture",
      chatgpt_user_id: "user-fixture",
    },
  };
  const token = `${part({ alg: "none" })}.${part(claims)}.fixture`;
  const tokens = {
    id_token: token,
    access_token: token,
    refresh_token: "fixture",
    account_id: "acct-fixture",
  };
  const auth = { auth_mode: "chatgpt", tokens, last_refresh: new Date().toISOString() };
  writeFileSync(join(codex, "auth.json"), JSON.stringify(auth));
  writeFileSync(
    join(codex, "config.toml"),
    `chatgpt_base_url = "${base}/backend-api"\nopenai_base_url = "${base}/backend-api/codex"\n`,
  );
  return codex;
}

async function translate(
  codex: string,
  model: string,
  tls: ReturnType<typeof certificates>,
  rejected = false,
) {
  const mock = backend(tls, rejected);
  const home = mkdtempSync(join(tmpdir(), "codex-translate-home-"));
  try {
    const request = {
      operation: "translate",
      model,
      effort: "low",
      target_lang: "zh-CN",
      prompt_version: "contract",
      token_refresh: false,
      blocks: BLOCKS,
    };
    const child = Bun.spawn([process.execPath, COLLECTOR, codex], {
      stdin: new TextEncoder().encode(JSON.stringify(request)),
      stdout: "pipe",
      stderr: "pipe",
      timeout: 60_000,
      env: {
        PATH: process.env.PATH ?? "",
        HOME: home,
        CODEX_HOME: fixtureHome(home, `https://127.0.0.1:${mock.server.port}`),
        CODEX_CA_CERTIFICATE: tls.ca,
      },
    });
    const [stdout, stderr, code] = await Promise.all([
      new Response(child.stdout).text(),
      new Response(child.stderr).text(),
      child.exited,
    ]);
    return { stdout, stderr, code, ...mock };
  } finally {
    mock.server.stop(true);
    rmSync(home, { recursive: true, force: true });
  }
}

async function verify(codex: string, model: string, tls: ReturnType<typeof certificates>) {
  const { stdout, stderr, code, paths, requests } = await translate(codex, model, tls);
  assert.equal(code, 0, `${model}: ${stderr}`);
  assert.deepEqual(JSON.parse(stdout), { translations: TRANSLATED, tokens_used: 120 });
  assert.equal(requests.length, 1, `${model}: one model request`);
  const [{ bytes, body }] = requests as [(typeof requests)[number]];
  assert.equal(body.model, model);
  assert.deepEqual(body.tools ?? [], [], `${model}: no tools`);
  const prompt = formatBatchPrompt("zh-CN", BLOCKS);
  const allowed = new Set([contract.base_instructions, TRANSLATION_SYSTEM_PROMPT, prompt]);
  assert.ok(allowed.has(body.instructions ?? prompt), `${model}: instructions`);
  const texts = body.input.flatMap((item) => (item.content ?? []).map((part) => part.text ?? ""));
  for (const text of texts) assert.ok(allowed.has(text), `${model}: injected context: ${text}`);
  for (const text of [TRANSLATION_SYSTEM_PROMPT, prompt])
    assert.equal(texts.filter((other) => other === text).length, 1, `${model}: sent once`);
  for (const item of body.input)
    assert.ok(contract.input_items.includes(item.type), `${model}: input item ${item.type}`);
  const overhead = bytes - TRANSLATION_SYSTEM_PROMPT.length - prompt.length;
  assert.ok(overhead <= contract.max_overhead_bytes, `${model}: ${overhead} bytes of overhead`);
  for (const path of paths)
    assert.ok(contract.backend_paths.includes(path), `${model}: backend request ${path}`);
  console.log(`${model}: ${bytes} bytes, ${overhead} beside the rules and the prompt`);
}

const [codex, write] = process.argv.slice(2);
if (!codex) throw new Error("usage: codex-translate-contract.ts CODEX [--write]");
const version = run([codex, "--version"]).split(" ").at(-1);
const dir = mkdtempSync(join(tmpdir(), "codex-translate-contract-"));
try {
  const tls = certificates(dir);
  for (const model of contract.models) await verify(codex, model, tls);
  const rejected = await translate(codex, contract.models[0] ?? "", tls, true);
  assert.equal(rejected.code, 1, "a rejected token fails");
  assert.match(rejected.stderr, /authentication required/);
  if (write === "--write") {
    writeFileSync(
      new URL("../contracts/codex-translate-request.json", import.meta.url),
      `${JSON.stringify({ ...contract, codex_version: version }, null, 2)}\n`,
    );
  } else {
    assert.equal(version, contract.codex_version, "the recorded Codex version");
  }
  console.log(`codex ${version}: translation contract holds`);
} finally {
  rmSync(dir, { recursive: true, force: true });
}
