// The v1 SDK validates requests, builds wire messages and reports invalid calls
// to its callers as exceptions. Only these existing boundary functions may throw.
const boundaries = new Map([
  ["automation/automation.ts", ["proposeAutomation"]],
  ["swarm/swarm.ts", ["proposeSwarm"]],
  ["provider-packs/provider-pack.ts", ["proposeHold", "proposeProviderDispatch"]],
  ["provider-packs/quota-hold-worker.ts", ["proposeQuotaChange"]],
  ["session-supervisor-pack/supervisor.ts", ["validateSnapshot"]],
  ["session-supervisor-pack/top-arbiter.ts", ["buildTopArbiterRequest", "buildTopArbiterRequests"]],
]);

function create(context) {
  const file = context.filename;
  const sdk = file.split("/contracts/actor-sdk-v1/")[1];
  const test = file.endsWith(".test.ts") || file.includes("/tests/");
  const rule = !test && !file.endsWith("/worker.ts") && !file.endsWith("-worker.ts");
  const report = (node, message) => context.report({ node, message });
  function checkSource(node) {
    if (
      rule &&
      node.source &&
      node.importKind !== "type" &&
      node.exportKind !== "type" &&
      !node.source.value?.startsWith(".")
    ) {
      report(node, "Rules may import only local modules at runtime.");
    }
  }
  function checkData(node) {
    if (test) return;
    const data = context.sourceCode
      .getAncestors(node)
      .find((n) => n.type === "TSInterfaceDeclaration" || n.type === "TSTypeAliasDeclaration");
    // Scratch collections and the private draft may change during one decision.
    if (sdk && (!data || ["Draft", "WorkingState", "SeededTickState"].includes(data.id.name)))
      return;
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
      if (test || sdk === "transition.ts" || sdk === "harness.ts") return;
      const owner = context.sourceCode
        .getAncestors(node)
        .find((n) => n.type === "FunctionDeclaration");
      if (sdk && boundaries.get(sdk)?.includes(owner?.id?.name)) return;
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
    Identifier(node) {
      if (!rule) return;
      if (
        [
          "Date",
          "setTimeout",
          "setInterval",
          "setImmediate",
          "performance",
          "require",
          "eval",
          "queueMicrotask",
          "Bun",
          "process",
          "crypto",
          "fetch",
          "WebSocket",
        ].includes(node.name)
      ) {
        report(node, "Pass time and effects into rules as data.");
      }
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
