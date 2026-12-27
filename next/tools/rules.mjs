// Adapted from actors/rules.mjs at 68e580ad7ad79c634f211474a3e522253b27a265.
import { relative } from "node:path";
function create(context) {
  const file = relative(process.cwd(), context.filename);
  if (!file.startsWith("packs/")) return {};
  const test = file.endsWith(".test.ts") || file.includes("/tests/");
  const rule = !test;
  const report = (node, message) => context.report({ node, message });
  function checkSource(node) {
    if (
      node.source &&
      (!test || node.source.value !== "bun:test") &&
      node.importKind !== "type" &&
      node.exportKind !== "type" &&
      !node.source.value?.startsWith(".")
    ) {
      report(node, "Rules may import only local modules at runtime.");
    }
  }
  function checkData(node) {
    if (test) return;
    report(node, "Actor data must be readonly.");
  }
  return {
    ImportDeclaration: checkSource,
    ExportNamedDeclaration: checkSource,
    ExportAllDeclaration: checkSource,
    ImportExpression(node) {
      if (rule) report(node, "No dynamic imports in rules.");
    },
    ThrowStatement(node) {
      if (test) return;
      report(node, "Return a Refusal from a reducer.");
    },
    TSPropertySignature(node) {
      if (!node.readonly) checkData(node);
    },
    TSIndexSignature(node) {
      if (!node.readonly) checkData(node);
    },
    TSArrayType(node) {
      if (node.parent.operator !== "readonly") checkData(node);
    },
    TSTypeReference(node) {
      if (["Array", "Map", "Set"].includes(node.typeName.name)) checkData(node);
    },
    MemberExpression(node) {
      if (!rule) return;
      const name = node.computed ? node.property.value : node.property.name;
      if (["random", "randomUUID", "getRandomValues"].includes(name))
        report(node, "Pass randomness into rules as data.");
    },
  };
}

export default { meta: { name: "actor" }, rules: { pure: { create } } };
