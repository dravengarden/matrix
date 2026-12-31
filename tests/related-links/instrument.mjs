// Insert a counter at the entry of every function and every block of the page
// sources. A block is a branch, a loop body, a catch or what follows a statement
// that can leave the function early.
// Run ONLY in a disposable checkout. The ordinary build commands follow unchanged.
//   node instrument.mjs /path/to/checkout /path/to/functions.json [--tests]
// Counters keep every line number, so a recorded range is a range of the revision.
import { execFileSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { join, resolve } from "node:path";

const root = resolve(process.argv[2]);
const { parseSync } = await import(createRequire(join(root, "web/package.json")).resolve("vite"));
const git = (...args) => execFileSync("git", ["-C", root, ...args], { encoding: "utf8", maxBuffer: 64 << 20 });
if (git("status", "--porcelain", "--untracked-files=no")) throw Error("clean disposable checkout required");
const revision = git("rev-parse", "HEAD").trim();

// Build tools and tests run in Node. The page never does.
const skip = /(\.test|\.isolated|\.stories|\.d)\.tsx?$|\/(tests?|fixtures?|node_modules|storybook|build)\/|^web\/(vite\.config|bootAssets|productName|lazyParts|test-preload)\.ts$|^next\/contract\/build\.ts$/;
const wanted = /^(web\/[^/]+|web\/src\/.+|components\/.+|next\/gui\/.+|next\/install\/[^/]+|next\/contract\/[^/]+|next\/crates\/.+\.generated)\.tsx?$/;
const every = git("ls-files", "-z").split("\0").filter((file) => wanted.test(file));
// Unit tests follow last, so the numbers of the page stay the same without them.
const units = process.argv[4] === "--tests"
  ? every.filter((file) => /(\.test|\.isolated)\.tsx?$|^next\/gui\/fixture\//.test(file)) : [];
const files = [...every.filter((file) => !skip.test(file)), ...units];

const functions = [];
const text = (key) => key?.name ?? (typeof key?.value === "string" ? key.value : undefined);
function called(node) {
  return node?.type === "MemberExpression" ? text(node.property) : text(node);
}
function nameOf(node, parent) {
  if (node.id) return node.id.name;
  switch (parent?.type) {
    case "VariableDeclarator": return text(parent.id) ?? "pattern";
    case "Property": case "MethodDefinition": case "PropertyDefinition": return text(parent.key) ?? "computed";
    case "AssignmentExpression": return called(parent.left) ?? "assigned";
    case "CallExpression": case "NewExpression": return `(${called(parent.callee) ?? "call"})`;
    case "JSXExpressionContainer": return "(jsx)";
    case "ExportDefaultDeclaration": return "default";
    default: return "(anonymous)";
  }
}

for (const file of files) {
  const code = readFileSync(join(root, file), "utf8");
  const parsed = parseSync(file, code, { lang: file.endsWith("x") ? "tsx" : "ts", sourceType: "module", preserveParens: true });
  if (parsed.errors.length) throw Error(`${file}: ${parsed.errors[0].message}`);
  const lines = [0];
  for (const match of code.matchAll(/\n/g)) lines.push(match.index + 1);
  const line = (offset) => {
    let low = 0, high = lines.length;
    while (high - low > 1) {
      const mid = (low + high) >> 1;
      if (lines[mid] <= offset) low = mid; else high = mid;
    }
    return low + 1;
  };
  const edits = [];
  const row = (name, first, last) => functions.push([file, name, line(first), line(last - 1)]) - 1;
  const block = (scope, first, last) => `;globalThis.__h?.(${row(`${scope} {}`, first, last)});`;
  // Whether a statement can leave the block it stands in.
  const leaves = (node) => {
    if (!node || typeof node !== "object") return false;
    if (Array.isArray(node)) return node.some(leaves);
    if (/^(ReturnStatement|ThrowStatement|BreakStatement|ContinueStatement)$/.test(node.type)) return true;
    if (/Function|^Class|Expression$/.test(node.type ?? "")) return false;
    return Object.values(node).some(leaves);
  };
  const statements = (list, scope) => list.forEach((statement, i) => {
    const next = list[i + 1];
    if (next && !statement.directive && leaves(statement))
      edits.push([next.start, block(scope, next.start, list.at(-1).end)]);
  });
  const branch = (node, scope) => {
    if (!node) return;
    if (node.type === "BlockStatement") {
      if (node.body.length) edits.push([node.start + 1, block(scope, node.start, node.end)]);
    } else if (node.type !== "IfStatement" && node.type !== "EmptyStatement") {
      edits.push([node.start, "{" + block(scope, node.start, node.end)], [node.end, "}"]);
    }
  };
  const arm = (node, scope) => {
    // A name or a constant alone executes nothing worth a link.
    if (/^(Identifier|Literal|MemberExpression|ThisExpression|TemplateLiteral|UnaryExpression)$/.test(node.type)) return;
    edits.push([node.start, `(globalThis.__h?.(${row(`${scope} {}`, node.start, node.end)}),`], [node.end, ")"]);
  };
  const visit = (node, parent, scope) => {
    if (Array.isArray(node)) return node.forEach((child) => visit(child, parent, scope));
    if (!node || typeof node.type !== "string") return;
    let inner = scope;
    // Start code of a module stays as it is, or unused modules would stay too.
    if (scope !== "") switch (node.type) {
      case "BlockStatement": case "FunctionBody": statements(node.body, scope); break;
      case "IfStatement": branch(node.consequent, scope); branch(node.alternate, scope); break;
      case "ForStatement": case "ForInStatement": case "ForOfStatement": case "WhileStatement": case "DoWhileStatement":
        branch(node.body, scope); break;
      case "CatchClause": branch(node.body, scope); break;
      case "SwitchCase":
        if (node.consequent.length) edits.push([node.consequent[0].start, block(scope, node.start, node.end)]);
        break;
      case "ConditionalExpression": arm(node.consequent, scope); arm(node.alternate, scope); break;
      case "LogicalExpression": arm(node.right, scope); break;
    }
    if (/^(FunctionDeclaration|FunctionExpression|ArrowFunctionExpression)$/.test(node.type) && node.body) {
      const id = functions.length;
      const name = nameOf(node, parent);
      inner = scope === "" ? name : `${scope}/${name}`;
      // A method's own node starts after its key. Count the key line too.
      const start = /^(Property|MethodDefinition|PropertyDefinition|VariableDeclarator)$/.test(parent?.type) ? parent.start : node.start;
      functions.push([file, inner, line(start), line(node.end - 1)]);
      const call = `globalThis.__h?.(${id})`;
      if (node.body.type === "BlockStatement" || node.body.type === "FunctionBody") {
        let at = node.body.start + 1;
        for (const statement of node.body.body ?? node.body.statements) {
          if (!statement.directive) break;
          at = statement.end;
        }
        edits.push([at, `;${call};`]);
      } else if (/^(CallExpression|MemberExpression|Identifier|Literal|ParenthesizedExpression|JSXElement|TemplateLiteral)$/.test(node.body.type)) {
        // The counter returns undefined. This form leaves the end of the text
        // as it was, which the text replacements of the web build look for.
        edits.push([node.body.start, `${call} ?? `]);
      } else {
        edits.push([node.body.start, `(${call},`], [node.body.end, ")"]);
      }
    }
    for (const [key, value] of Object.entries(node)) if (value && typeof value === "object" && key !== "parent") visit(value, node, inner);
  };
  visit(parsed.program, undefined, "");
  // At one place everything closes from the inside out, then opens from the
  // outside in. The walk goes from the outside in, so later openings are inner.
  const closing = (text) => text === ")" || text === "}";
  const ordered = edits.map((edit, order) => [...edit, order]).sort((a, b) =>
    a[0] - b[0] || Number(closing(b[1])) - Number(closing(a[1])) || (closing(a[1]) ? b[2] - a[2] : a[2] - b[2]));
  let output = "", from = 0;
  for (const [at, insert] of ordered) {
    output += code.slice(from, at) + insert;
    from = at;
  }
  writeFileSync(join(root, file), output + code.slice(from));
}
writeFileSync(process.argv[3], JSON.stringify({ revision, functions }));
console.log(`${files.length} files, ${functions.length} functions and blocks at ${revision}`);
