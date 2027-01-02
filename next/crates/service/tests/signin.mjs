// Exercise the built server with a loopback-only HTTPS proxy. Never forward a request.
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { createHash, generateKeyPairSync, randomBytes, sign, verify } from "node:crypto";
import { once } from "node:events";
import { readFileSync, writeFileSync } from "node:fs";
import { createServer, get } from "node:http";
import { createServer as tlsServer } from "node:https";
import { resolve } from "node:path";
import { createInterface } from "node:readline";

// With a third argument it only is the issuer, for a service that a test starts.
const [, , binary, config, serve] = process.argv;
const settings = JSON.parse(readFileSync(config));
const issuer = "https://cardea.stormbird.xyz/oidc/v1";
const client = randomBytes(16).toString("base64url");
const callback = settings.signin.public_origin + "/auth/callback";
const digest = data => createHash("sha256").update(data).digest("base64url");
const { privateKey, publicKey } = generateKeyPairSync("ed25519");
const { d, x } = privateKey.export({ format: "jwk" });
const kid = digest(Buffer.concat(["cardea-key-v1", "eddsa-ed25519", Buffer.from(x, "base64url")].map(value => {
    const bytes = Buffer.from(value);
    const length = Buffer.alloc(4);
    length.writeUInt32BE(bytes.length);
    return Buffer.concat([length, bytes]);
})));
writeFileSync("seed", d, { mode: 0o600 });
Object.assign(settings, {
    settings_security: true, settings_providers: true, settings_login: true, session_login: true,
});
Object.assign(settings.signin, {
    protocol: "v1", v1_seed_file: resolve("seed"),
    v1_profile: { issuer, principal_id: client, kid, callback_uri: callback, subject: "person" },
});
writeFileSync(config, JSON.stringify(settings));

const rsa = generateKeyPairSync("rsa", { modulusLength: 3072 });
const { n, e, kty } = rsa.publicKey.export({ format: "jwk" });
const idKey = { n, e, kty, use: "sig", alg: "RS256", kid: digest(JSON.stringify({ e, kty, n })) };
const encode = value => Buffer.from(JSON.stringify(value)).toString("base64url");
const decode = value => JSON.parse(Buffer.from(value, "base64url"));
const now = () => Math.floor(Date.now() / 1000);
const seen = new Set();
let pushed, uri, scenario, exchanges = 0;
function answer(path, body) {
    if (path === "/oidc/v1/jwks") return { keys: [idKey] };
    const form = Object.fromEntries(new URLSearchParams(body));
    const [header, claims, signature] = form.client_assertion.split(".");
    assert(verify(null, Buffer.from(header + "." + claims), publicKey, Buffer.from(signature, "base64url")));
    assert.equal(decode(header).alg, "EdDSA");
    assert.equal(decode(header).kid, kid);
    const proof = decode(claims);
    assert.equal(proof.aud, issuer);
    assert.equal(proof.iss, client);
    assert.equal(proof.sub, client);
    assert(proof.jti && !seen.has(proof.jti));
    seen.add(proof.jti);
    assert.equal(form.client_assertion_type, "urn:ietf:params:oauth:client-assertion-type:jwt-bearer");
    assert.equal(form.client_id, client);
    assert.equal(form.redirect_uri, callback);
    if (path === "/oidc/v1/par") {
        assert.equal(form.scope, "openid");
        assert.equal(form.response_type, "code");
        assert.equal(form.code_challenge_method, "S256");
        assert(form.nonce && form.state);
        pushed = form;
        uri = "urn:ietf:params:oauth:request_uri:" + randomBytes(32).toString("base64url");
        return { request_uri: uri, expires_in: 300, extension: true };
    }
    assert.equal(path, "/oidc/v1/token");
    assert.equal(form.grant_type, "authorization_code");
    assert.equal(form.code, "local");
    assert.equal(digest(form.code_verifier), pushed.code_challenge);
    exchanges++;
    const time = now();
    const identity = { iss: issuer, aud: client, sub: "person", nonce: pushed.nonce,
        iat: time, auth_time: time, exp: time + 300 };
    if (scenario === "expired") Object.assign(identity, { iat: time - 5, auth_time: time - 5, exp: time });
    if (scenario === "stale") identity.auth_time -= 40;
    if (["iss", "aud", "nonce", "sub"].includes(scenario)) identity[scenario] = "wrong";
    const alg = scenario === "algorithm" ? "HS256" : "RS256";
    const input = encode({ alg, typ: "JWT", kid: idKey.kid }) + "." + encode(identity);
    const sig = sign("sha256", Buffer.from(input), rsa.privateKey).toString("base64url");
    return { id_token: input + "." + sig, token_type: "Bearer", access_token: "unused", expires_in: 300 };
}

execFileSync("openssl", ["req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1",
    "-subj", "/CN=local", "-addext", "subjectAltName=DNS:cardea.stormbird.xyz",
    "-addext", "basicConstraints=critical,CA:FALSE", "-keyout", "key", "-out", "cert"], { stdio: "ignore" });
const stub = tlsServer({ key: readFileSync("key"), cert: readFileSync("cert") }, async (req, res) => {
    let body = "";
    for await (const bytes of req) body += bytes;
    const data = answer(req.url, body);
    res.setHeader("Content-Type", scenario === "html" ? "text/html" : "application/json; charset=utf-8");
    res.end(JSON.stringify(data));
});
const proxy = createServer();
proxy.on("connect", (req, socket) => {
    assert.equal(req.url, "cardea.stormbird.xyz:443");
    socket.write("HTTP/1.1 200 OK\r\n\r\n");
    stub.emit("connection", socket);
});
proxy.listen(0, "127.0.0.1");
await once(proxy, "listening");
const address = "http://127.0.0.1:" + proxy.address().port;
async function batch(cases) {
    const child = spawn(binary, ["--config", config], {
        env: { ...process.env, SSL_CERT_FILE: resolve("cert"), SSL_CERT_DIR: "",
            HTTPS_PROXY: address, https_proxy: address, NO_PROXY: "", no_proxy: "" },
        stdio: ["ignore", "pipe", "inherit"], timeout: 30000,
    });
    const exit = once(child, "exit");
    try {
        const [listen] = await Promise.race([
            once(createInterface({ input: child.stdout }), "line"),
            exit.then(() => { throw new Error("service exited before listening"); }),
        ]);
        const request = async (path, cookie = "", extra = {}) => {
            const headers = { host: settings.public_name, cookie, ...extra };
            const [res] = await once(get("http://" + listen + path, { headers }), "response");
            let body = "";
            for await (const chunk of res) body += chunk;
            return { status: res.statusCode, body, location: res.headers.location,
                cookie: res.headers["set-cookie"]?.[0].split(";")[0] };
        };
        for (scenario of cases) {
            const start = await request("/auth/sign-in");
            if (scenario === "html") {
                assert.equal(start.status, 503);
                continue;
            }
            assert.equal(start.status, 303, scenario);
            const url = new URL(start.location);
            assert.equal(url.origin + url.pathname, issuer + "/authorize");
            assert.equal(url.searchParams.get("request_uri"), uri);
            assert.equal(url.searchParams.get("client_id"), client);
            const params = new URLSearchParams({ state: pushed.state, code: "local", iss: issuer });
            if (scenario === "missing") params.delete("iss");
            if (scenario === "wrong") params.set("iss", issuer + "/");
            if (scenario === "duplicate") params.append("iss", issuer);
            const before = exchanges;
            const finish = await request("/auth/callback?" + params, start.cookie);
            const rejected = ["missing", "wrong", "duplicate"].includes(scenario);
            assert.equal(exchanges - before, rejected ? 0 : 1, scenario);
            if (scenario !== "valid") {
                assert.equal(finish.status, 401, scenario);
                continue;
            }
            assert.equal(finish.status, 303);
            const me = await request("/v1/me", finish.cookie);
            assert.equal(me.status, 200);
            assert.equal(JSON.parse(me.body).person, "person");
            const security = await request("/v1/settings/security", finish.cookie);
            assert.equal(security.status, 200);
            const places = await request("/v1/settings/providers", finish.cookie, {
                "x-matrix-login-places": "1",
            });
            assert.equal(places.status, 200);
            assert.deepEqual(JSON.parse(places.body).providers, []);
        }
    } finally {
        child.kill();
        await exit;
    }
}
if (serve) {
    writeFileSync("issuer.json", JSON.stringify({ proxy: address, cert: resolve("cert") }));
    console.log("ready");
    // Each line is the address of the service where the person signs in.
    for await (const listen of createInterface({ input: process.stdin })) {
        const ask = async (path, cookie = "") => {
            const headers = { host: settings.public_name, cookie };
            const [res] = await once(get("http://" + listen + path, { headers }), "response");
            res.resume();
            return res.headers["set-cookie"][0].split(";")[0];
        };
        const pending = await ask("/auth/sign-in");
        const params = new URLSearchParams({ state: pushed.state, code: "local", iss: issuer });
        console.log(await ask("/auth/callback?" + params, pending));
    }
    process.exit();
}
try {
    // One of the four starts is reserved for an already signed-in browser.
    await batch(["valid", "missing", "wrong"]);
    await batch(["duplicate", "aud", "iss"]);
    await batch(["nonce", "algorithm", "sub"]);
    await batch(["expired", "stale", "html"]);
} finally {
    proxy.close();
}
