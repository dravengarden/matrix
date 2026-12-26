// Rules without a built-in Oxlint equivalent. Applied to actor source only.
export default {
  meta: { name: "actor" },
  rules: {
    pure: {
      meta: { type: "problem", schema: [] },
      create(context) {
        function report(node, message) {
          context.report({ node, message });
        }
        function property(node) {
          if (!node.readonly) report(node, "Actor data must be readonly");
        }
        return {
          ThrowStatement(node) {
            report(node, "Return a Refusal");
          },
          TSPropertySignature: property,
          TSIndexSignature: property,
          TSArrayType(node) {
            if (node.parent.operator !== "readonly") report(node, "Use readonly arrays");
          },
          TSTypeReference(node) {
            if (["Array", "Map", "Set"].includes(node.typeName.name)) {
              report(node, "Use readonly collections");
            }
          },
          ImportExpression(node) {
            report(node, "Dynamic imports are unavailable in rules");
          },
        };
      },
    },
  },
};
