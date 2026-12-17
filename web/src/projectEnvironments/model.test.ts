import { test } from "bun:test";
import { assert, assertEquals } from "../../../tools/test-assert";
import {
  clearEnvironmentRequest,
  environmentRows,
  hasEnvironmentRequest,
  parseEnvironmentRequest,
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

test("every difference is shown, including unknown fields and dropped ones", () => {
  const rows = environmentRows(
    { project: "matrix", resources: { memory_mib: 8192 }, env: { OLD: "1" } },
    { project: "matrix", profile: "heavy-build", future: true } as never,
  );
  const changed = rows
    .filter((row) => row.changed)
    .map(({ label, before, after }) => [label, before, after]);
  assertEquals(changed, [
    ["Profile", "standard", "heavy-build"],
    ["Memory", "8192 MiB", "40960 MiB"],
    ["Variable OLD", "1", "Not set"],
    ["future", "Not set", "true"],
  ]);
});

test("the limits shown for a profile are the ones Matrix applies", async () => {
  const wire = await Bun.file(
    new URL("../../../components/wire/src/project_environment.rs", import.meta.url),
  ).text();
  const limits = wire.slice(wire.indexOf("pub const fn limits(self)"));
  assert(/Self::Standard => 24 \* 1024,\s+Self::HeavyBuild => 40 \* 1024,/.test(limits));
  assert(/cpu_weight: 100,\s+tasks_max: 32_768,/.test(limits));
});

test("a request for another project than the stored one shows the change", () => {
  const rows = environmentRows({ project: "matrix" }, { project: "vela" });
  assertEquals(rows[0], { label: "Project", before: "matrix", after: "vela", changed: true });
});
