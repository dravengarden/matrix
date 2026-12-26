// Rules without built-in Oxlint equivalents.
export default {
  meta: { name: "pack" },
  rules: {
    pure: {
      meta: { type: "problem", schema: [] },
      /** @param {{report(issue: {node: unknown, message: string}): void}} context */
      create(context) {
        /** @param {unknown} node @param {string} message */
        const report = (node, message) => context.report({ node, message });
        /** @param {{readonly?: boolean}} node */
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
          /** @param {{parent: {operator?: string}}} node */
          TSArrayType(node) {
            if (node.parent.operator !== "readonly") report(node, "Use readonly arrays");
          },
          /** @param {{typeName: {name?: string}}} node */
          TSTypeReference(node) {
            if (["Array", "Map", "Set"].includes(node.typeName.name ?? ""))
              report(node, "Use readonly collections");
          },
        };
      },
    },
  },
};
