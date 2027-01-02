// A made-up Cardea for stand.sh, on the real one's name inside the stand's own
// network. It writes the settings that make the staged service use it. One button
// approves, in place of the passkey.
import assert from "node:assert/strict";
import { createHash, createPublicKey, generateKeyPairSync, randomBytes, sign, verify } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { join } from "node:path";

const { STAND = "", SLOW_CONFIG = "{}" } = process.env;
const settings = JSON.parse(readFileSync(join(STAND, "root/settings.json"), "utf8")) as { signin: Record<string, unknown> };
const issuer = "https://cardea.stormbird.xyz/oidc/v1", client = randomBytes(16).toString("base64url");
const callback = "https://service.invalid/auth/callback", owner = String(settings.signin["owner"]);
const digest = (data: string | Buffer): string => createHash("sha256").update(data).digest("base64url");
const { privateKey } = generateKeyPairSync("ed25519");
const publicKey = createPublicKey(privateKey);
const { d = "", x = "" } = privateKey.export({ format: "jwk" });
const kid = digest(Buffer.concat(["cardea-key-v1", "eddsa-ed25519", Buffer.from(x, "base64url")].map((value) => {
  const bytes = Buffer.from(value), length = Buffer.alloc(4);
  length.writeUInt32BE(bytes.length);
  return Buffer.concat([length, bytes]);
})));
writeFileSync(join(STAND, "seed"), d, { mode: 0o600 });
const rsa = generateKeyPairSync("rsa", { modulusLength: 3072 });
const { n, e, kty }: JsonWebKey = rsa.publicKey.export({ format: "jwk" });
const idKey = { n, e, kty, use: "sig", alg: "RS256", kid: digest(JSON.stringify({ e, kty, n })) };
const encode = (value: object): string => Buffer.from(JSON.stringify(value)).toString("base64url");
const decode = (value = ""): Record<string, string> => JSON.parse(Buffer.from(value, "base64url").toString()) as Record<string, string>;
const pushed = new Map<string, Record<string, string>>(), codes = new Map<string, Record<string, string>>();

function answer(path: string, body: string): object {
  if (path === "/oidc/v1/jwks") return { keys: [idKey] };
  const form = Object.fromEntries(new URLSearchParams(body));
  const [header, claims, signature = ""] = (form["client_assertion"] ?? "").split(".");
  assert(verify(null, Buffer.from(header + "." + claims), publicKey, Buffer.from(signature, "base64url")));
  assert.equal(decode(header)["kid"], kid);
  assert.equal(decode(claims)["iss"], client);
  assert.equal(form["redirect_uri"], callback);
  if (path === "/oidc/v1/par") {
    const uri = "urn:ietf:params:oauth:request_uri:" + randomBytes(32).toString("base64url");
    pushed.set(uri, form);
    return { request_uri: uri, expires_in: 300 };
  }
  const code = form["code"] ?? "", asked = codes.get(code);
  assert(path === "/oidc/v1/token" && asked);
  codes.delete(code);
  assert.equal(digest(form["code_verifier"] ?? ""), asked["code_challenge"]);
  const time = Math.floor(Date.now() / 1000);
  const input = encode({ alg: "RS256", typ: "JWT", kid: idKey.kid }) + "." + encode({ iss: issuer, aud: client, sub: owner, nonce: asked["nonce"], iat: time, auth_time: time, exp: time + 300 });
  return { id_token: input + "." + sign("sha256", Buffer.from(input), rsa.privateKey).toString("base64url"), token_type: "Bearer", access_token: "unused", expires_in: 300 };
}

createServer((request, response) => {
  let body = "";
  request.on("data", (part: Buffer) => { body += part.toString(); }).on("end", () => {
    const url = new URL(request.url ?? "", issuer);
    try {
      if (url.pathname === "/oidc/v1/authorize") {
        const uri = url.searchParams.get("request_uri") ?? "", asked = pushed.get(uri);
        assert(asked);
        pushed.delete(uri);
        const code = randomBytes(16).toString("base64url");
        codes.set(code, asked);
        const back = new URLSearchParams({ state: asked["state"] ?? "", code, iss: issuer });
        response.writeHead(200, { "content-type": "text/html" }).end(`<!doctype html><title>Cardea</title><a id="approve" href="${callback}?${back.toString().replaceAll("&", "&amp;")}">Approve</a>`);
        return;
      }
      const data = JSON.stringify(answer(url.pathname, body));
      response.writeHead(200, { "content-type": "application/json" }).end(data);
    } catch (error) {
      console.log(url.pathname, String(error));
      response.writeHead(400).end();
    }
  });
}).listen(8090, "127.0.0.1", () => {
  const signin = { ...settings.signin, issuer, protocol: "v1", v1_seed_file: join(STAND, "seed"),
    v1_profile: { issuer, principal_id: client, kid, callback_uri: callback, subject: owner } };
  writeFileSync(join(STAND, "config.json"), JSON.stringify({ ...JSON.parse(SLOW_CONFIG) as object, signin, component_updates: join(STAND, "updates"),
    ...(process.env["NODE"] === undefined ? {} : { role: { main: { nodes: true } } }) }));
});
