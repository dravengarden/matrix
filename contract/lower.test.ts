import { test } from "bun:test";
import { assertEquals } from "../tools/test-assert.ts";
import { build } from "./build.ts";
import { lower } from "./lower.ts";
import { generate, modules } from "./generate.ts";

function rejects(source: string): void {
  try {
    lower("namespace Demo; " + source);
  } catch (error) {
    if (error instanceof Error && !(error instanceof RangeError)) return;
    throw error;
  }
  throw new Error("accepted: " + source);
}

test("refuse unsupported constructs even in unreachable declarations", () => {
  for (const bad of [
    "alias B = Int<1,0>;",
    "alias B = Int<0,9007199254740992>;",
    "alias B = Text<1.5>;",
    'alias B = Token<"é","a",1>;',
    "alias B = A<1>;",
    "alias B = Missing;",
    "alias B = B;",
    "alias B = C; alias C = B;",
    "alias A = Bool;",
    "model B extends Contract {}",
    "model B { x: A = true; }",
    "model B { constructor: A; }",
    "model B { x: A; x: A; }",
    "model B { ...Contract; }",
    "enum B { x,x }",
    "model B {x:A;tag:A;} union C { B }",
    'alias T = "a"; model B {tag:T;} union C { B,B }',
    '@doc("no") model B {}',
    'import "bad";',
    "alias B = unknown;",
  ])
    rejects("alias A = Bool; model Contract {state:A;} " + bad);
});

test("bound the longest path including shared references", () => {
  const chain = Array.from({ length: 23 }, (_, i) => "alias A" + (i + 1) + " = A" + i + ";");
  const source = "alias A0 = Bool; " + chain.join("");
  rejects(source + "model Contract {state:A23;}");
  lower("namespace Demo; " + source + "model Contract {state:A22;}");
  rejects(
    "alias V = Bool; model Contract {state:A;} model A {" +
      Array.from({ length: 257 }, (_, i) => "a" + i + ":V;").join("") +
      "}",
  );
});

test("stable across declaration order and whitespace", () => {
  const a = lower("namespace Demo; alias X = Bool; model Contract {state:X;}");
  const b = lower("namespace Demo; model Contract { state: X; } alias X = Bool;");
  assertEquals(JSON.stringify(a), JSON.stringify(b));
  assertEquals(generate(a), generate(b));
});

test("the checked-in types and content-addressed descriptor are current", async () => {
  await build(import.meta.dir, true);
});

test("bound names, nodes and bytes independently", () => {
  const root = "alias V = Bool; model Contract {state:V;}";
  rejects(root + Array.from({ length: 1023 }, (_, i) => "alias V" + i + " = V;").join(""));
  const fields = Array.from({ length: 256 }, (_, i) => "a" + i + ":V;").join("");
  rejects(root + Array.from({ length: 32 }, (_, i) => "model A" + i + "{" + fields + "}").join(""));
  rejects(root + " ".repeat(262144));
});

test("large contracts keep generated modules within the actor file limit", () => {
  const fields = Array.from({ length: 100 }, (_, i) => "model Row" + i + " { label: Label; }").join(
    "\n",
  );
  const d = lower(
    "namespace Large; alias Label = Text<80>; " + fields + " model Contract { command: Row99; }",
  );
  const files = modules(d);
  assertEquals(files.size > 1, true);
  assertEquals(files.has("contract.generated.ts"), true);
  for (const text of files.values()) assertEquals(text.split("\n").length <= 800, true);
});

test("finite numbers are exclusive to a view answer, even through aliases", () => {
  const defs = "alias N = Finite; alias Ns = List<N, 2>; model Answer { values: Ns; } ";
  const view = "model Contract { command: Command; }";
  lower("namespace Demo; " + defs + "model Command {} " + view);
  rejects(defs + "model Command { facts: Ns; }" + view);
  rejects(defs + "model Command {} model Contract {command: Command; state: Answer;}");
  rejects(defs + "model Command {} model Contract {command: Command; effects: Ns;}");
  rejects(defs + "model Command {} model Message { value: N; }" + view);
  rejects("alias N = Finite; model Command {}" + view);
});
