import { test } from "bun:test";
import { assert, assertEquals } from "../../../tools/test-assert";
import {
  clearEnvironmentRequest,
  environmentRequestUrl,
  environmentRows,
  hasEnvironmentRequest,
  inAppRequestHash,
  parseEnvironmentRequest,
  requestIsStored,
} from "./model";

// `{"fields":{"env":{"NOTE":"é"},"project":"matrix"},"revision":2,"slug":"matrix"}`
// as the server encodes it (see `environment_tests.rs`).
const ENCODED =
  "eyJmaWVsZHMiOnsiZW52Ijp7Ik5PVEUiOiLDqSJ9LCJwcm9qZWN0IjoibWF0cml4In0sInJldmlzaW9uIjoyLCJzbHVnIjoibWF0cml4In0";
const link = (value: unknown) =>
  `#environment-request=${Buffer.from(JSON.stringify(value)).toString("base64url")}`;

test("an approval link carries the exact request", () => {
  assertEquals(parseEnvironmentRequest(`#environment-request=${ENCODED}`), {
    slug: "matrix",
    revision: 2,
    fields: { project: "matrix", env: { NOTE: "é" } },
  });
  assert(!hasEnvironmentRequest("#task=call"));
  assertEquals(clearEnvironmentRequest(`#task=a&environment-request=${ENCODED}`), "#task=a");
});

test("a damaged link is reported instead of guessed", () => {
  const good = { slug: "matrix", revision: 0, fields: { project: "matrix" } };
  assert(parseEnvironmentRequest(link(good)) !== null);
  for (const bad of [
    "#environment-request=",
    "#environment-request=%%%",
    link({ ...good, slug: "../x" }),
    link({ ...good, revision: -1 }),
    link({ ...good, fields: [] }),
    link({ ...good, fields: {} }),
  ]) {
    assertEquals(parseEnvironmentRequest(bad), null);
    assert(hasEnvironmentRequest(bad));
  }
});

test("every difference is shown with defaults filled in", () => {
  const rows = environmentRows(
    {
      project: "matrix",
      resources: { memory_mib: 8192 },
      env: { OLD: "1", SAME: "é", WAS: "Not set" },
    },
    { project: "matrix", profile: "heavy-build", env: { SAME: "é", NEW: "a\u202eb" } },
  );
  const changed = rows
    .filter((row) => row.changed)
    .map(({ label, before, after }) => [label, before, after]);
  assertEquals(changed, [
    ["Profile", "standard", "heavy-build"],
    ["Memory", "8192 MiB", "40960 MiB"],
    ["Variable OLD", '"1"', null],
    ["Variable WAS", '"Not set"', null],
    ["Variable NEW", null, '"a\\u{202e}b"'],
  ]);
});

test("added access is shown entry by entry", () => {
  const rows = environmentRows(
    { project: "cardea", access: ["cloudflare"] },
    {
      project: "cardea",
      profile: "host-admin",
      access: ["apple-release"],
      write: ["/srv/a\u202eb"],
    },
  );
  assertEquals(
    rows.filter((row) => row.changed).map(({ label, before, after }) => [label, before, after]),
    [
      ["Profile", "standard", "host-admin (no isolation)"],
      ["Memory", "24576 MiB", "40960 MiB"],
      ['Access "cloudflare"', "Allowed", null],
      ['Access "apple-release"', null, "Allowed"],
      ['Can change "/srv/a\\u{202e}b"', null, "Allowed"],
    ],
  );
});

test("a link asks only for what is shown", () => {
  const request = (fields: unknown) =>
    parseEnvironmentRequest(link({ slug: "m", revision: 0, fields }))?.fields ?? null;
  // Matrix reads null as the default, so the page must not show "null".
  assertEquals(request({ project: "m", resources: { memory_mib: null, tasks_max: 200 } }), {
    project: "m",
    resources: { tasks_max: 200 },
  });
  assertEquals(request({ project: "m", future: true }), null);
  assertEquals(request({ project: "m", resources: { memory: 1 } }), null);
  assertEquals(request({ project: "m", env: { A: 1 } }), null);
  assertEquals(request({ project: "m", access: "cloudflare" }), null);
  assertEquals(request({ project: "m", write: [1] }), null);
  assertEquals(request({ project: "m", write: ["/a"] }), { project: "m", write: ["/a"] });
  const inherited = '{"slug":"m","revision":0,"fields":{"project":"m","__proto__":1}}';
  assertEquals(
    parseEnvironmentRequest(`#environment-request=${Buffer.from(inherited).toString("base64url")}`),
    null,
  );
  // The largest document Matrix stores: 32 variables of 4096 bytes.
  const env = Object.fromEntries(
    Array.from({ length: 32 }, (_, index) => [`V${index}`, "x".repeat(4096)]),
  );
  assertEquals(request({ project: "m", env }), { project: "m", env });
});

test("the limits shown for a profile are the ones Matrix applies", async () => {
  const wire = await Bun.file(
    new URL("../../../components/wire/src/project_environment.rs", import.meta.url),
  ).text();
  const limits = wire.slice(wire.indexOf("pub const fn limits(self)"));
  assert(
    /Self::Standard => 24 \* 1024,\s+Self::HeavyBuild \| Self::HostAdmin => 40 \* 1024,/.test(
      limits,
    ),
  );
  assert(/cpu_weight: 100,\s+tasks_max: 32_768,/.test(limits));
});

test("a request for another project than the stored one shows the change", () => {
  const rows = environmentRows({ project: "matrix" }, { project: "vela" });
  assertEquals(rows[0], { label: "Project", before: "matrix", after: "vela", changed: true });
});

test("only an approval link for this Matrix opens in place", () => {
  const here = new URL("https://matrix.example/?x=1#session=s1");
  const opened = inAppRequestHash(`https://matrix.example/#environment-request=${ENCODED}`, here);
  assertEquals(opened, `#session=s1&environment-request=${ENCODED}`);
  assertEquals(
    environmentRequestUrl(opened ?? "", here.origin),
    `https://matrix.example/#environment-request=${ENCODED}`,
  );
  for (const other of [
    `https://elsewhere.example/#environment-request=${ENCODED}`,
    `https://matrix.example/docs#environment-request=${ENCODED}`,
    "https://matrix.example/#heading",
    "https://matrix.example/#environment-request=",
    "mailto:a@example.com",
  ])
    assertEquals(inAppRequestHash(other, here), null);
});

test("an approval made elsewhere counts only when the stored content is the request", () => {
  const request = { slug: "m", revision: 2, fields: { project: "m", profile: "heavy-build" } };
  const stored = (revision: number, profile: string, archived = false) => ({
    slug: "m",
    revision,
    archived,
    payload: { project: "m", profile },
  });
  assert(requestIsStored(request, stored(3, "heavy-build")));
  assert(!requestIsStored(request, stored(2, "heavy-build")));
  assert(!requestIsStored(request, stored(3, "standard")));
  assert(!requestIsStored(request, stored(3, "heavy-build", true)));
  assert(!requestIsStored(request, null));
});
