// Only these three public files belong in the proxy's document root.
export async function assets(): Promise<ReadonlyMap<string, Blob>> {
  const root = import.meta.dir;
  const build = await Bun.build({
    entrypoints: [root + "/app.ts"],
    target: "browser",
    minify: true,
  });
  const script = build.outputs[0];
  if (!build.success || script === undefined || build.outputs.length !== 1)
    throw new Error("Expected one browser bundle");
  return new Map<string, Blob>([
    ["index.html", Bun.file(root + "/index.html")],
    ["app.css", Bun.file(root + "/app.css")],
    ["app.js", script],
  ]);
}
