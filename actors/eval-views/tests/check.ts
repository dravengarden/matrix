import { assert, assertEquals } from "../../../tools/test-assert.ts";
function record(raw: unknown): raw is Readonly<Record<string, unknown>> {
  return raw !== null && typeof raw === "object" && !Array.isArray(raw);
}
export function object(raw: unknown): Readonly<Record<string, unknown>> {
  assert(record(raw));
  return raw;
}
export function list(raw: unknown): readonly unknown[] {
  assert(Array.isArray(raw));
  return raw;
}
export function text(raw: unknown): string {
  assert(typeof raw === "string");
  return raw;
}
export function number(raw: unknown): number {
  assert(typeof raw === "number");
  return raw;
}
// Compare every field with one fixed absolute + relative tolerance across engines.
export function check(actual: unknown, expected: unknown, path: string): void {
  if (typeof expected === "number") {
    const x = number(actual);
    assert(
      Math.abs(x - expected) <= 1e-9 * Math.max(1, Math.abs(expected)),
      path + " " + x + " vs " + expected,
    );
  } else if (Array.isArray(expected)) {
    const values = list(actual);
    assertEquals(values.length, expected.length, path);
    list(expected).forEach((v, i) => check(values[i], v, path + "[" + i + "]"));
  } else if (record(expected)) {
    const values = object(actual);
    assertEquals(Object.keys(values).sort(), Object.keys(expected).sort(), path);
    for (const [k, v] of Object.entries(expected)) check(values[k], v, path + "." + k);
  } else assertEquals(actual, expected, path);
}
