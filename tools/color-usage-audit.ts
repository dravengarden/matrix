/** Source inventory, not a rendered-style or dataflow evaluator. */
import { execFileSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";

const named = "aliceblue antiquewhite aqua aquamarine azure beige bisque black blanchedalmond blue blueviolet brown burlywood cadetblue chartreuse chocolate coral cornflowerblue cornsilk crimson cyan darkblue darkcyan darkgoldenrod darkgray darkgrey darkgreen darkkhaki darkmagenta darkolivegreen darkorange darkorchid darkred darksalmon darkseagreen darkslateblue darkslategray darkslategrey darkturquoise darkviolet deeppink deepskyblue dimgray dimgrey dodgerblue firebrick floralwhite forestgreen fuchsia gainsboro ghostwhite gold goldenrod gray grey green greenyellow honeydew hotpink indianred indigo ivory khaki lavender lavenderblush lawngreen lemonchiffon lightblue lightcoral lightcyan lightgoldenrodyellow lightgray lightgrey lightgreen lightpink lightsalmon lightseagreen lightskyblue lightslategray lightslategrey lightsteelblue lightyellow lime limegreen linen magenta maroon mediumaquamarine mediumblue mediumorchid mediumpurple mediumseagreen mediumslateblue mediumspringgreen mediumturquoise mediumvioletred midnightblue mintcream mistyrose moccasin navajowhite navy oldlace olive olivedrab orange orangered orchid palegoldenrod palegreen paleturquoise palevioletred papayawhip peachpuff peru pink plum powderblue purple rebeccapurple red rosybrown royalblue saddlebrown salmon sandybrown seagreen seashell sienna silver skyblue slateblue slategray slategrey snow springgreen steelblue tan teal thistle tomato turquoise violet wheat white whitesmoke yellow yellowgreen transparent currentcolor";
const palette = "(?:primary|secondary|error|warning|info|success|text|background|action|common|grey|divider)";
const patterns: [string, RegExp][] = [
  ["hex", /#[\da-f]{8}\b|#[\da-f]{6}\b|#[\da-f]{4}\b|#[\da-f]{3}\b/gi],
  ["function", /\b(?:rgb|rgba|hsl|hsla|oklch|oklab|lab|lch|hwb|color)\(/g],
  ["computed", /\b(?:color-mix|alpha|darken|lighten|mixColor|mixHex|dimHex|rgbaHex|mix|readable|withAlpha|makeTone|emphasize)\(/g],
  ["palette", /\b(?:\w+\.)?palette\.(?!mode\b)[\w.]+/g],
  ["palette", new RegExp(`["']${palette}\\.[\\w.]+["']|\\bcolor\\s*=\\s*["']${palette}["']`, "g")],
  ["token", /\b(?:tokens|uiTokens|ui|t)\.(?:surface|text|tones|accent|accentSecondary|border)\.[\w.]+/g],
  ["variable", /\bvar\(\s*--[\w-]+/g],
  ["named", new RegExp(`(?:["']|:\\s*|=\\s*["'])\\b(?:${named.replaceAll(" ", "|")})\\b(?=["';,}\\s])`, "gi")],
  ["named", new RegExp(`(?:\\(|,)\\s*\\b(?:${named.replaceAll(" ", "|")})\\b(?=[\\s,)])`, "gi")],
];
function balanced(source: string, start: number): string {
  let depth = 0;
  let quote = "";
  for (let i = start; i < source.length; i++) {
    const c = source[i];
    if (quote) {
      if (c === "\\") i++;
      else if (c === quote) quote = "";
    } else if (c === '"' || c === "'" || c === "`") quote = c;
    else if (c === "(") depth++;
    else if (c === ")" && --depth === 0) return source.slice(start, i + 1);
  }
  return source.slice(start, start + 1);
}
function area(file: string): string {
  if (file.startsWith("site/")) return "marketing CSS";
  if (file.startsWith("stories/")) return "drafts";
  if (/ProviderIcon|brand/i.test(file)) return "provider marks";
  if (/sparkline|chart/i.test(file)) return "charts";
  if (/markdown|mdlive/i.test(file)) return "markdown";
  if (/cmTheme|syntax|editor/i.test(file)) return "code editor";
  if (/review|diff/i.test(file)) return "review/diff";
  if (/transcript|message|terminal/i.test(file)) return "transcript";
  if (/\/ui\/|theme/i.test(file)) return "design system";
  if (/desktop/i.test(file)) return "desktop";
  if (/mobile/i.test(file)) return "mobile";
  return "shared/other";
}
export function scanColorUsage(file: string, source: string) {
  // Preserve offsets and line numbers while blanking ordinary comments.
  const clean = source.replace(/\/\*[\s\S]*?\*\/|^\s*\/\/[^\n]*/gm, (s) => s.replace(/[^\n]/g, " "));
  const rows = [];
  for (const [kind, regex] of patterns) {
    for (const match of clean.matchAll(regex)) {
      const index = match.index;
      const before = clean.slice(0, index);
      const line = before.split("\n").length;
      const context = clean.slice(before.lastIndexOf("\n") + 1, clean.indexOf("\n", index) < 0 ? undefined : clean.indexOf("\n", index)).trim();
      let raw = ["function", "computed", "variable"].includes(kind) ? match[0].split("(")[0] + balanced(clean, index + match[0].indexOf("(")) : match[0];
      if (kind === "named") {
        raw = raw.replace(/^[^a-z]+/i, "").toLowerCase();
        if (!/color|background|fill|stroke|shadow|border|gradient|palette|rgba?|transparent|currentcolor/i.test(context)) continue;
        if (/^[,(]/.test(match[0]) && !/gradient\(|color-mix\(|shadow:/i.test(context)) continue;
      }
      if (["computed", "function"].includes(kind) && /function\s*$/.test(before)) continue;
      const enclosing = [...before.matchAll(/\b(?:function|class)\s+(\w+)|\bconst\s+([A-Z]\w*)\s*=/g)].at(-1);
      // Palette paths are not token paths even if they contain text.
      if (kind === "token" && raw.includes("palette.")) continue;
      rows.push({ file, line, column: index - before.lastIndexOf("\n"), kind, raw, area: area(file), enclosing: enclosing?.[1] ?? enclosing?.[2] ?? null, context });
    }
  }
  return rows.sort((a, b) => a.line - b.line || a.column - b.column || a.kind.localeCompare(b.kind));
}

/** The audit and the source guard share lexical scanning and exclusions. */
export function isColorSourceFile(file: string): boolean {
  return (/^(web\/src\/|stories\/src\/stories\/Drafts\/)/.test(file) || /^web\/[^/]+\.html$/.test(file) || file.endsWith(".css")) &&
    /\.(tsx?|jsx?|css|svg|html|json)$/.test(file) &&
    !/(?:^|\/)(?:vendor|vendored|third_party|node_modules|dist|target|generated|__tests__)(?:\/|$)|\.(?:test|spec|fixture|generated)\.|BrowserConformance\.|\/fixtures\//i.test(file);
}

function counts(values: string[]) {
  const result: Record<string, number> = {};
  for (const value of values) result[value] = (result[value] ?? 0) + 1;
  return Object.fromEntries(Object.entries(result).sort(([a], [b]) => a.localeCompare(b)));
}

if (import.meta.main) {
  const output = process.argv[2];
  if (!output) throw new Error("Usage: bun tools/color-usage-audit.ts OUTPUT.json");
  const files = execFileSync("git", ["ls-files", "-z"], { encoding: "utf8" })
    .split("\0").filter(isColorSourceFile).sort();
  const rows = files.flatMap((file) => scanColorUsage(file, readFileSync(file, "utf8")));
  const summary = { files: files.length, occurrences: rows.length, kinds: counts(rows.map((r) => r.kind)), areas: counts(rows.map((r) => r.area)) };
  writeFileSync(output, JSON.stringify({ summary, files, rows }, null, 2) + "\n");
  console.log(JSON.stringify(summary, null, 2));
}
