// Rules without built-in Oxlint equivalents.
export default {
  meta: { name: "pack" },
  rules: {
    pure: {
      meta: { type: "problem", schema: [] },
      create(context) {
        const report = (node, message) => context.report({ node, message });
        const property = (node) => {
          if (!node.readonly) report(node, "Declare readonly data");
        };
        return {
          ThrowStatement(node) {
            report(node, "Return a Refusal");
          },
          ImportExpression(node) {
            report(node, "Use a static import");
          },
          TSPropertySignature: property,
          TSIndexSignature: property,
          TSArrayType(node) {
            if (node.parent.operator !== "readonly") report(node, "Use readonly arrays");
          },
          TSTypeReference(node) {
            if (["Array", "Map", "Set"].includes(node.typeName.name))
              report(node, "Use readonly collections");
          },
        };
      },
    },
  },
};
