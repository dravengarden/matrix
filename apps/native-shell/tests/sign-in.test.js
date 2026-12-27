// Run with Bun. For the migration checks set MATRIX_SIGNIN_FIXTURE to a
// local directory containing web/{src/{JoinedAccess.tsx,authNavigation.ts},
// public/sw.js} and next/gui/{off.ts,off-worker.js} from the GUI versions under test.
// No host names or network requests are needed.
import { test } from "bun:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { runInNewContext } from "node:vm";

const source = (name) => readFileSync(join(import.meta.dir, "..", name), "utf8");
const fixture = process.env.MATRIX_SIGNIN_FIXTURE;
const gui = (name) => readFileSync(join(fixture, name), "utf8");

test("iPhone and iPad keep the service and its sibling issuer inside the app-bound domain", () => {
  assert.doesNotMatch(source("tauri/src/lib.rs"), /\.on_navigation\(/);
  const config = JSON.parse(source("tauri/tauri.conf.json"));
  assert.equal(config.app.windows[0].limitNavigationsToAppBoundDomains, true);
  const remote = new URL(source("loader/index.html").match(/const REMOTE = "([^"]+)"/)[1]);
  const domains = source("tauri/Info.ios.plist").match(
    /<key>WKAppBoundDomains<\/key>\s*<array>([\s\S]*?)<\/array>/,
  )[1];
  assert.equal(remote.protocol, "https:");
  const parent = remote.hostname.slice(remote.hostname.indexOf(".") + 1);
  assert.ok(parent.includes(".") && domains.includes(`<string>${parent}</string>`));
});

test("Mac external opener handles new windows and leaves ordinary navigation alone", () => {
  const links = source("tauri/src/links.rs");
  assert.match(links, /window\.on_new_window\(/);
  assert.doesNotMatch(links + source("tauri/src/lib.rs"), /\.on_navigation\(/);
});

function bridge(platform, page, messages) {
  const handler = { addEventListener() {}, postMessage: (message) => messages.push(message) };
  if (platform === "Android") {
    const path = "android/app/src/main/java/xyz/stormbird/matrix/";
    const kotlin = source(`${path}AuthenticationBrowser.kt`);
    assert.doesNotMatch(source(`${path}MainActivity.kt`) + kotlin, /shouldOverrideUrlLoading/);
    const script = kotlin.match(/val SCRIPT = """([\s\S]*?)"""/)[1];
    const name = kotlin.match(/const val BRIDGE = "([^"]+)"/)[1];
    page[name] = handler;
    runInNewContext(script.replace("$BRIDGE", name), page);
  } else {
    const apple = source("apple/Sources/cowboy-app/CowboyNativeTweaks.mm");
    const body = apple
      .split("static NSString *matrixAuthenticationBrowserScript(void) {")[1]
      .split("\n}")[0];
    const script = Array.from(body.matchAll(/@"([^"]*)"/g), (match) => match[1]).join("");
    page.webkit = { messageHandlers: { matrixAuthenticationBrowser: handler } };
    runInNewContext(script, { window: page });
  }
}

for (const platform of ["iPhone/iPad", "Android"]) {
  test(`${platform} browser presentation requires an explicit bridge call`, () => {
    const messages = [];
    const page = {};
    bridge(platform, page, messages);
    assert.equal(messages.length, 0);
    page.__matrixOpenAuthenticationBrowser("https://issuer.invalid/");
    assert.equal(messages.length, 1);
  });
}

// Execute the two real sign-in controls. The JSX factory returns props so the
// test clicks the rendered button without loading React or a native runtime.
function clickSource(retired) {
  const file = gui(retired ? "next/gui/off.ts" : "web/src/JoinedAccess.tsx");
  const body = retired
    ? file.slice(file.indexOf("async function mayNavigate"))
    : `${gui("web/src/authNavigation.ts")}\n${file.slice(file.indexOf("function subscribe"))}`;
  const transpiler = new Bun.Transpiler({
    loader: "tsx",
    tsconfig: { compilerOptions: { jsx: "react", jsxFactory: "h" } },
  });
  return transpiler.transformSync(body.replace(/^export /gm, ""));
}

function worker(retired) {
  const listeners = {};
  const self = {
    location: { origin: "https://service.invalid" },
    MatrixDeviceProof: { install() {} },
    addEventListener: (type, handler) => {
      listeners[type] ??= [];
      listeners[type].push(handler);
    },
  };
  const guard = retired ? gui("next/gui/off-worker.js") : "";
  runInNewContext(`${guard}\n${gui("web/public/sw.js")}`, { self, importScripts() {}, URL });
  function dispatch(type, event) {
    let stopped = false;
    event.stopImmediatePropagation = () => {
      stopped = true;
    };
    for (const handler of listeners[type]) {
      handler(event);
      if (stopped) break;
    }
  }
  return {
    message: (event) => dispatch("message", event),
    fetch: (event) => dispatch("fetch", event),
  };
}

for (const platform of ["iPhone/iPad", "Android", "Mac"]) {
  for (const retired of [false, true]) {
    test.skipIf(!fixture)(
      `${platform} ${retired ? "old-off" : "joined"} sign-in requests same-window navigation`,
      async () => {
        const navigation = Promise.withResolvers();
        const messages = [];
        const location = { assign: navigation.resolve };
        const page = { matrixNewAccess: "signed-out", location };
        if (platform !== "Mac") bridge(platform, page, messages);
        const button = {};
        const document = {
          querySelector: () => null,
          body: { append() {} },
          createElement: (tag) =>
            tag === "button" ? button : { dataset: {}, append() {}, showModal() {} },
        };
        const sw = worker(retired);
        const serviceWorker = {
          controller: { postMessage: (data, ports) => sw.message({ data, ports }) },
          addEventListener() {},
          removeEventListener() {},
          async getRegistration() {},
        };
        const entry = retired ? "locked(true)" : "JoinedAccess().onClick()";
        runInNewContext(`${clickSource(retired)}\n${entry}`, {
          window: page,
          location,
          document,
          navigator: { serviceWorker },
          Button: "button",
          h: (_, props) => props,
          useSyncExternalStore: (_, read) => read(),
          useState: () => ["idle", () => {}],
          record: (v) => v !== null && typeof v === "object",
          MessageChannel,
          setTimeout,
          clearTimeout,
        });
        if (retired) button.onclick();
        assert.equal(await navigation.promise, "/auth/sign-in");
        assert.deepEqual(messages, []);
      },
    );
  }
}

for (const retired of [false, true]) {
  test.skipIf(!fixture)(
    `${retired ? "old-off" : "joined"} worker leaves sign-in and callback to the network`,
    () => {
      const sw = worker(retired);
      for (const path of ["/auth/sign-in", "/auth/callback?code=fake&state=fake"]) {
        sw.fetch({
          request: { url: `https://service.invalid${path}`, method: "GET", mode: "navigate" },
          respondWith: () => assert.fail("worker answered a sign-in navigation"),
        });
      }
    },
  );
}
