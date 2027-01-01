/** Vite's static closure of the modules required to bring up either surface.
 * Match module ids rather than output filenames: query-qualified recovery
 * imports can get differently named facades or share a generated chunk. */
interface BootChunk {
  fileName: string;
  facadeModuleId: string | null;
  modules: Record<string, unknown>;
  imports: readonly string[];
  viteMetadata?: { importedCss: ReadonlySet<string> };
}

/** What a conversation needs after its surface runs, in the page as a list. The
 * loader reads these files whole before it imports them (readingParts.ts). */
export function readingAssetPaths(chunks: readonly BootChunk[]): string[] {
  const closure = (name: string): string[] =>
    bootAssetPaths(chunks, (id) => new RegExp(`(?:^|/)${name}\\.tsx$`).test(id));
  const [mobile, desktop] = ["MobileApp", "DesktopApp"].map(closure);
  return closure("MarkdownImpl").filter((path) => !mobile?.includes(path) || !desktop?.includes(path));
}

/** WebKit applies no new `<style>` while a stylesheet link of the page still
 * loads, and Emotion adds each rule as one. A slow file would leave everything
 * drawn meanwhile without any look. A link for another medium holds nothing
 * back; it counts as soon as it is here, before the waiting code runs. */
export function looseStylesheets(helper: string): string {
  const waits = /(\w+)\.addEventListener\(["'`]load["'`], ?(\w+)\);?/g;
  const appended = "document.head.appendChild(link);";
  const [wait, ...more] = [...helper.matchAll(waits)];
  if (!wait || more.length > 0 || wait[1] !== "link" || helper.split(appended).length !== 2) {
    throw new Error("Unknown preload helper of Vite");
  }
  // A failed link that stays would count as a loaded sheet at the next attempt.
  const gone = 'if (isCss) link.addEventListener("error", () => link.remove());';
  return helper
    .replace(appended, `if (isCss) link.media = "print";\n${gone}\n${appended}`)
    .replace(wait[0], `link.addEventListener("load", () => { link.media = "all"; ${wait[2]!}(); });`);
}

/** Puts lazyParts.ts around the helper through which every import() goes. */
export function repeatedReads(helper: string, module: string): string {
  const name = /export const (__vitePreload) = /g;
  if ([...helper.matchAll(name)].length !== 1) throw new Error("Unknown preload helper of Vite");
  return `import { lazyParts } from ${JSON.stringify(module)};\n${helper.replace(name, "const $1Once = ")}
export const __vitePreload = /* @__PURE__ */ lazyParts(__vitePreloadOnce);`;
}

/** Lazy chunks the Desktop cockpit always mounts on its first screen. A swap
 * into a build without them fails when the Controller is restarting, which a
 * deploy usually does moments after publishing the Web release. */
const cockpitChunks = [
  "CockpitMainPane", "CockpitSidebarChrome", "DesktopCommandHost", "DesktopComposer",
  "DesktopGlobalActions", "DesktopRegionShortcut", "DesktopSplitterHint", "DesktopStageMenus",
  "DesktopStatusLine", "DesktopTabStrip", "DesktopTopBarControls", "DesktopWorkspace",
];
/** First interactive surface only. The offline set also contains the other
 * layout, recovery entries, settings and languages read after first paint. */
export function startAssetPaths(chunks: readonly BootChunk[]): string[][] {
  const first = (roots: string[]): string[] => {
    const pattern = new RegExp(`(?:^|/)(?:${roots.join("|")})[.]tsx?$`);
    return bootAssetPaths(chunks, (id) => pattern.test(id));
  };
  return [
    // The workspace and composer implementations arrive as dependencies.
    // Their lazy re-export facades are not requested by this first screen.
    first([
      "DesktopApp", "DesktopCockpitShell", "CockpitMainPane", "CockpitSidebarChrome",
      "DesktopGlobalActions", "DesktopRegionShortcut", "DesktopStageMenus", "DesktopTabStrip", "DesktopTopBarControls",
    ]),
    first(["MobileApp", "MobileComposer"]),
  ];
}

/** What agents write most, with what these build on. They are one file, stored
 * with the app. Any other language is read when a block of code names it. */
export const commonLanguages = new RegExp(`/node_modules/refractor/lang/(?:${[
  "c", "clike", "cpp", "csharp", "css", "diff", "docker", "go", "graphql", "ini", "java", "javascript",
  "jsx", "kotlin", "less", "lua", "makefile", "markdown", "markup", "markup-templating", "nix", "perl",
  "php", "powershell", "protobuf", "python", "regex", "ruby", "rust", "scss", "sql", "swift", "toml",
  "tsx", "typescript", "yaml",
].join("|")})\\.js$`);

/** Read after the first conversation (later.ts) and stored with the app. */
const laterRoots = [
  "MobileComposer", "documents/DraftEditor", "SettingsShell", "fuzzyPinyin",
  "ComposerSheet", "SessionStartSettings", "EditorExtensionsDialog", "DesktopPinnedDocPill",
];

const bootRoot = new RegExp(
  `(?:^|/)(?:MarkdownImpl|MobileApp|DesktopApp|DesktopCockpitShell|${[...laterRoots, ...cockpitChunks].join("|")})\\.tsx?(?:\\?.*)?$`,
);

export function isBootRoot(moduleId: string): boolean {
  return bootRoot.test(moduleId);
}

export function bootAssetPaths(chunks: readonly BootChunk[], isRoot = isBootRoot): string[] {
  const byName = new Map(chunks.map((chunk) => [chunk.fileName, chunk]));
  const pending = chunks.filter((chunk) =>
    [chunk.facadeModuleId ?? "", ...Object.keys(chunk.modules)].some(isRoot) ||
    // The file itself, not the empty one that stands for each language.
    (isRoot === isBootRoot && Object.keys(chunk.modules).some((id) => commonLanguages.test(id)))
  ).map((chunk) => chunk.fileName);
  const visited = new Set<string>();
  const assets = new Set<string>();
  while (pending.length > 0) {
    const name = pending.pop()!;
    const chunk = byName.get(name);
    if (!chunk || visited.has(name)) continue;
    visited.add(name);
    assets.add(name);
    for (const css of chunk.viteMetadata?.importedCss ?? []) assets.add(css);
    pending.push(...chunk.imports);
  }
  return [...assets].map((name) => `/${name}`).sort();
}

// Run against the actual emitted graph on every production build. The entry
// can acquire an eager dependency through a shared chunk or a side-effect
// import even when its own import list looks clean.
export function checkedBootAssets(chunks: readonly BootChunk[]): string[] {
  // Recovery facades belong in this list. A retry without a network opens the
  // cached shell, which then imports the recovery identity and nothing else;
  // leaving it out turns every offline retry into the same module failure.
  const assets = bootAssetPaths(chunks);
  const byName = new Map(chunks.map((chunk) => [chunk.fileName, chunk]));
  const main = chunks.find((chunk) => /^assets\/main-[^/]+\.js$/.test(chunk.fileName));
  if (!main) throw new Error("Missing main entry chunk");
  const pending = [main.fileName];
  const visited = new Set<string>();
  while (pending.length) {
    const name = pending.pop()!;
    if (visited.has(name)) continue;
    visited.add(name);
    if (/^assets\/(editor|highlighter)-/.test(name)) {
      throw new Error(`Heavy static dependency of main: ${name}`);
    }
    pending.push(...(byName.get(name)?.imports ?? []));
  }
  const boot = new Set([...assets, ...Array.from(visited, (name) => `/${name}`)]);
  if (assets.length === 0 || boot.size >= 90) throw new Error(`Unexpected boot size: ${boot.size}`);
  for (const chunk of chunks) {
    if (visited.has(chunk.fileName) && chunk.facadeModuleId?.includes("?bundle-recovery")) {
      throw new Error(`Eager recovery facade: ${chunk.fileName}`);
    }
  }
  return assets;
}
