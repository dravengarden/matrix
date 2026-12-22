// Columbus project design standard checker (see PROJECT-DESIGN.md).
//
// Self-contained on purpose: each project vendors this one file as
// `scripts/design-check.ts` and runs it from its own `just verify` with
// `node scripts/design-check.ts`. Edit it only in Columbus `ux-design/`.

import { existsSync, readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";
import process from "node:process";

/** Version of the standard and this checker, bumped together. */
export const DESIGN_CHECK_VERSION = "0.1.1";

/** One violation; `subject` is the ID an approved exception row must name. */
export interface Finding {
    readonly code: string;
    readonly subject: string;
    readonly message: string;
}

/** Result of checking one project. */
export interface DesignReport {
    readonly mode: "warn" | "enforce";
    readonly findings: readonly Finding[];
    readonly excepted: readonly Finding[];
}

interface Config {
    readonly app: "tool" | "content" | "dev";
    readonly mode: "warn" | "enforce";
    readonly tokenSources: readonly string[];
    readonly components: readonly string[];
    readonly colorLiterals: number;
    readonly charts: boolean;
}

interface Rgba {
    readonly r: number;
    readonly g: number;
    readonly b: number;
    readonly a: number;
}

interface TokenRow {
    readonly light: string;
    readonly dark: string;
}

const DOC_PATHS = ["specs/ui/design.md", "docs/design.md"] as const;
const SECTIONS = [
    "Positioning",
    "Brand",
    "Tokens",
    "Layout",
    "Components",
    "Agent operations",
    "Verification",
    "Exceptions",
] as const;
const STATUSES = ["info", "success", "warning", "error"] as const;
const SURFACES = ["surface.canvas", "surface.panel", "surface.elevated"] as const;
const COLOR_TOKENS = [
    ...SURFACES,
    "text.primary",
    "text.secondary",
    "text.muted",
    "border.subtle",
    "border.strong",
    "accent.solid",
    "accent.onSolid",
    "accent.fg",
    "accent.bg",
    ...STATUSES.flatMap((status) => [`status.${status}.fg`, `status.${status}.bg`]),
    "focus.ring",
] as const;
const CHART_TOKENS = ["chart.series1", "chart.grid", "chart.axis"] as const;

/** Allowed ranges. `toolOnly` ranges do not bind content apps. */
const RANGES: readonly {
    readonly token: string;
    readonly unit: "px" | "ms";
    readonly min: number;
    readonly max: number;
    readonly toolOnly?: true;
}[] = [
    { token: "type.base", unit: "px", min: 12.5, max: 14, toolOnly: true },
    { token: "type.touchInput", unit: "px", min: 16, max: Infinity },
    { token: "radius.control", unit: "px", min: 6, max: 12, toolOnly: true },
    { token: "radius.panel", unit: "px", min: 6, max: 12, toolOnly: true },
    { token: "touch.default", unit: "px", min: 44, max: Infinity },
    { token: "touch.primary", unit: "px", min: 48, max: Infinity },
    { token: "motion.instant", unit: "ms", min: 0, max: 240 },
    { token: "motion.fast", unit: "ms", min: 0, max: 240 },
    { token: "motion.sheet", unit: "ms", min: 0, max: 240 },
];

/** Smallest OKLab distance at which two status or accent colors read as different. */
const MIN_DISTANCE = 0.08;
const COLOR_LITERAL =
    /(?<![\w&/#-])#(?:[0-9a-f]{8}|[0-9a-f]{6}|[0-9a-f]{3,4})(?![\w-])|\b(?:rgb|hsl)a?\(\s*[\d.][^)]*\)|\b(?:oklch|oklab|lch|lab)\(\s*[\d.][^)]*\)/gi;
const COMPONENT_FILE = /\.(?:[cm]?[jt]sx?|css|scss|svelte|vue|html)$/;
const TEST_FILE = /\.(?:test|spec|stories|fixture)\.[cm]?[jt]sx?$/;

function parseColor(text: string): Rgba | null {
    const value = text.trim().toLowerCase();
    const hex = /^#([0-9a-f]{3,8})$/.exec(value)?.[1];
    if (hex !== undefined) {
        const full = hex.length <= 4 ? hex.replace(/./g, "$&$&") : hex;
        if (full.length !== 6 && full.length !== 8) return null;
        const at = (i: number): number => Number.parseInt(full.slice(i, i + 2), 16);
        return { r: at(0), g: at(2), b: at(4), a: full.length === 8 ? at(6) / 255 : 1 };
    }
    const body = /^rgba?\(([^)]*)\)$/.exec(value)?.[1];
    if (body === undefined) return null;
    const parts = body.split(/[\s,/]+/).filter((part) => part !== "");
    if (parts.length !== 3 && parts.length !== 4) return null;
    const [r, g, b] = parts.map(Number);
    const alpha = parts[3];
    const a =
        alpha === undefined
            ? 1
            : alpha.endsWith("%")
              ? Number(alpha.slice(0, -1)) / 100
              : Number(alpha);
    if (r === undefined || g === undefined || b === undefined) return null;
    if ([r, g, b, a].some((channel) => !Number.isFinite(channel))) return null;
    return { r, g, b, a };
}

/** Parse a table value: a color, or `<color> @ NN%` for a tint derived in code. */
function parseTokenColor(text: string): { base: Rgba; color: Rgba } | null {
    const [literal, tint, ...rest] = text.split("@").map((part) => part.trim());
    const base = parseColor(literal ?? "");
    if (base === null || rest.length > 0) return null;
    if (tint === undefined) return { base, color: base };
    const percent = /^(\d+(?:\.\d+)?)%$/.exec(tint)?.[1];
    if (percent === undefined || Number(percent) > 100) return null;
    return { base, color: { ...base, a: Number(percent) / 100 } };
}

function over(top: Rgba, bottom: Rgba): Rgba {
    const mix = (t: number, b: number): number => t * top.a + b * (1 - top.a);
    return { r: mix(top.r, bottom.r), g: mix(top.g, bottom.g), b: mix(top.b, bottom.b), a: 1 };
}

function linearChannel(raw: number): number {
    const c = raw / 255;
    return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
}

function linear(color: Rgba): readonly [number, number, number] {
    return [linearChannel(color.r), linearChannel(color.g), linearChannel(color.b)];
}

/** WCAG contrast ratio of two opaque colors. */
function contrast(a: Rgba, b: Rgba): number {
    const luminance = (color: Rgba): number => {
        const [r, g, bl] = linear(color);
        return 0.2126 * r + 0.7152 * g + 0.0722 * bl;
    };
    const [x, y] = [luminance(a), luminance(b)];
    return (Math.max(x, y) + 0.05) / (Math.min(x, y) + 0.05);
}

/** Euclidean OKLab distance of two opaque colors. */
function distance(a: Rgba, b: Rgba): number {
    const lab = (color: Rgba): readonly [number, number, number] => {
        const [r, g, bl] = linear(color);
        const l = Math.cbrt(0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * bl);
        const m = Math.cbrt(0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * bl);
        const s = Math.cbrt(0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * bl);
        return [
            0.2104542553 * l + 0.793617785 * m - 0.0040720468 * s,
            1.9779984951 * l - 2.428592205 * m + 0.4505937099 * s,
            0.0259040371 * l + 0.7827717662 * m - 0.808675766 * s,
        ];
    };
    const [x, y] = [lab(a), lab(b)];
    return Math.hypot(x[0] - y[0], x[1] - y[1], x[2] - y[2]);
}

/** Rows of every Markdown table in `text` whose first header cell is `header`. */
function tableRows(text: string, header: string): readonly (readonly string[])[] {
    const rows: string[][] = [];
    let inside = false;
    for (const line of text.split("\n")) {
        if (!line.trim().startsWith("|")) {
            inside = false;
            continue;
        }
        const cells = line
            .trim()
            .replace(/^\||\|$/g, "")
            .split("|")
            .map((cell) => cell.replaceAll("`", "").trim());
        if (cells[0] === header) inside = true;
        else if (inside && !/^:?-+:?$/.test(cells[0] ?? "")) rows.push(cells);
    }
    return rows;
}

function sectionText(doc: string, name: string): string | null {
    const lines = doc.split("\n");
    const start = lines.findIndex((line) =>
        new RegExp(`^## (?:\\d+\\.\\s+)?${name}\\s*$`).test(line),
    );
    if (start < 0) return null;
    const end = lines.findIndex((line, index) => index > start && line.startsWith("## "));
    return lines.slice(start + 1, end < 0 ? undefined : end).join("\n");
}

function isPathList(value: unknown): value is readonly string[] {
    return (
        Array.isArray(value) &&
        value.length > 0 &&
        value.every((item) => typeof item === "string" && item !== "")
    );
}

function parseConfig(doc: string): Config | string {
    const block = /```json design-check\n([\s\S]*?)\n```/.exec(doc)?.[1];
    if (block === undefined) return "missing a ```json design-check configuration block";
    let raw: unknown;
    try {
        raw = JSON.parse(block);
    } catch {
        return "the design-check configuration block is not valid JSON";
    }
    if (typeof raw !== "object" || raw === null) return "the configuration must be an object";
    const known = ["app", "mode", "tokenSources", "components", "colorLiterals", "charts"];
    const unknown = Object.keys(raw).find((key) => !known.includes(key));
    if (unknown !== undefined) return `unknown configuration key ${JSON.stringify(unknown)}`;
    const { app, mode, tokenSources, components, colorLiterals, charts } = raw as Record<
        string,
        unknown
    >;
    if (app !== "tool" && app !== "content" && app !== "dev") {
        return '`app` must be "tool", "content" or "dev"';
    }
    if (mode !== "warn" && mode !== "enforce") return '`mode` must be "warn" or "enforce"';
    if (!isPathList(tokenSources)) return "`tokenSources` must be a non-empty list of files";
    if (!isPathList(components)) return "`components` must be a non-empty list of directories";
    if (
        typeof colorLiterals !== "number" ||
        !Number.isInteger(colorLiterals) ||
        colorLiterals < 0
    ) {
        return "`colorLiterals` must be a non-negative integer";
    }
    if (typeof charts !== "boolean") return "`charts` must be true or false";
    return { app, mode, tokenSources, components, colorLiterals, charts };
}

function listFiles(root: string, path: string): readonly string[] {
    return readdirSync(join(root, path), { withFileTypes: true }).flatMap((entry) => {
        const child = `${path}/${entry.name}`;
        if (entry.isDirectory()) {
            return ["node_modules", "dist", "tests", "__tests__"].includes(entry.name)
                ? []
                : listFiles(root, child);
        }
        return entry.isFile() ? [child] : [];
    });
}

function readTokens(section: string, findings: Finding[]): ReadonlyMap<string, TokenRow> {
    const tokens = new Map<string, TokenRow>();
    for (const [name = "", source = "", light = "", dark = ""] of tableRows(section, "Token")) {
        if (tokens.has(name)) {
            findings.push({
                code: "TOKEN_DUPLICATE",
                subject: name,
                message: "listed more than once in the token table",
            });
        }
        if (source === "") {
            findings.push({
                code: "TOKEN_SOURCE_EMPTY",
                subject: name,
                message: "the Source column must name the project's own token",
            });
        }
        tokens.set(name, { light, dark });
    }
    return tokens;
}

function checkColors(
    tokens: ReadonlyMap<string, TokenRow>,
    config: Config,
    sourceColors: ReadonlySet<string>,
    findings: Finding[],
): void {
    const names = [
        ...COLOR_TOKENS,
        ...(config.charts ? CHART_TOKENS : []),
        ...[...tokens.keys()].filter((name) => /^chart\.series(?!1$)\d+$/.test(name)),
    ];
    for (const mode of ["light", "dark"] as const) {
        const colors = new Map<string, Rgba>();
        for (const name of names) {
            const row = tokens.get(name);
            if (row === undefined) {
                if (mode === "light") {
                    findings.push({
                        code: "TOKEN_MISSING",
                        subject: name,
                        message: "required token is not in the token table",
                    });
                }
                continue;
            }
            const parsed = parseTokenColor(row[mode]);
            if (parsed === null) {
                findings.push({
                    code: "TOKEN_VALUE_INVALID",
                    subject: name,
                    message: `${mode} value ${JSON.stringify(row[mode])} is not hex, rgb() or "<color> @ NN%"`,
                });
                continue;
            }
            if (!sourceColors.has(JSON.stringify(parsed.base))) {
                findings.push({
                    code: "TOKEN_SOURCE_DRIFT",
                    subject: name,
                    message: `${mode} value ${row[mode]} does not appear in ${config.tokenSources.join(", ")}`,
                });
            }
            colors.set(name, parsed.color);
        }
        const panel = colors.get("surface.panel");
        const needContrast = (fg: string, bg: string, minimum: number): void => {
            const [front, back] = [colors.get(fg), colors.get(bg)];
            if (front === undefined || back === undefined || panel === undefined) return;
            const base = over(back, panel);
            const ratio = contrast(over(front, base), base);
            if (ratio < minimum) {
                findings.push({
                    code: "CONTRAST_LOW",
                    subject: fg,
                    message: `${mode}: ${(Math.floor(ratio * 1000) / 1000).toFixed(3)}:1 on ${bg}, needs ${minimum}:1`,
                });
            }
        };
        for (const surface of SURFACES) {
            for (const text of ["text.primary", "text.secondary", "text.muted"]) {
                needContrast(text, surface, 4.5);
            }
            needContrast("focus.ring", surface, 3);
            needContrast("accent.fg", surface, 4.5);
            for (const status of STATUSES) needContrast(`status.${status}.fg`, surface, 4.5);
        }
        needContrast("accent.onSolid", "accent.solid", 4.5);
        needContrast("accent.fg", "accent.bg", 4.5);
        for (const status of STATUSES) {
            needContrast(`status.${status}.fg`, `status.${status}.bg`, 4.5);
        }
        for (const [a, b] of [
            ["status.error.fg", "accent.solid"],
            ["status.warning.fg", "accent.solid"],
            ["status.warning.fg", "status.error.fg"],
        ] as const) {
            const [x, y] = [colors.get(a), colors.get(b)];
            if (x === undefined || y === undefined || panel === undefined) continue;
            if (distance(over(x, panel), over(y, panel)) < MIN_DISTANCE) {
                findings.push({
                    code: "COLOR_TOO_CLOSE",
                    subject: a,
                    message: `${mode}: hard to tell apart from ${b}`,
                });
            }
        }
    }
}

function checkRanges(
    tokens: ReadonlyMap<string, TokenRow>,
    config: Config,
    findings: Finding[],
): void {
    for (const { token, unit, min, max, toolOnly } of RANGES) {
        const row = tokens.get(token);
        if (row === undefined) {
            findings.push({
                code: "TOKEN_MISSING",
                subject: token,
                message: "required token is not in the token table",
            });
            continue;
        }
        const values = row.dark === "same" ? [row.light] : [row.light, row.dark];
        for (const value of values) {
            const text = new RegExp(`^(\\d+(?:\\.\\d+)?)${unit}$`).exec(value)?.[1];
            if (text === undefined) {
                findings.push({
                    code: "TOKEN_VALUE_INVALID",
                    subject: token,
                    message: `${JSON.stringify(value)} is not a ${unit} value`,
                });
            } else if (
                (Number(text) < min || Number(text) > max) &&
                !(toolOnly === true && config.app === "content")
            ) {
                findings.push({
                    code: "TOKEN_OUT_OF_RANGE",
                    subject: token,
                    message: `${value} is outside ${max === Infinity ? `>= ${min}${unit}` : `${min}-${max}${unit}`}`,
                });
            }
        }
    }
}

function checkProject(root: string, doc: string, config: Config, findings: Finding[]): void {
    const missing = [...config.tokenSources, ...config.components].filter(
        (path) => !existsSync(join(root, path)),
    );
    for (const path of missing) {
        findings.push({
            code: "PATH_MISSING",
            subject: path,
            message: "configured path not found",
        });
    }

    const sourceColors = new Set<string>();
    for (const path of config.tokenSources) {
        if (missing.includes(path)) continue;
        for (const [literal] of readFileSync(join(root, path), "utf8").matchAll(COLOR_LITERAL)) {
            const color = parseColor(literal);
            if (color !== null) sourceColors.add(JSON.stringify(color));
        }
    }
    const tokens = readTokens(sectionText(doc, "Tokens") ?? "", findings);
    checkColors(tokens, config, sourceColors, findings);
    checkRanges(tokens, config, findings);

    const files = new Set(
        config.components
            .filter((path) => !missing.includes(path))
            .flatMap((path) => listFiles(root, path.replace(/\/$/, ""))),
    );
    let literals = 0;
    for (const path of files) {
        if (!COMPONENT_FILE.test(path) || TEST_FILE.test(path)) continue;
        if (config.tokenSources.includes(path)) continue;
        literals += [...readFileSync(join(root, path), "utf8").matchAll(COLOR_LITERAL)].length;
    }
    if (literals !== config.colorLiterals) {
        findings.push({
            code: literals > config.colorLiterals ? "COLOR_LITERAL_ADDED" : "COLOR_LITERAL_STALE",
            subject: "colorLiterals",
            message:
                literals > config.colorLiterals
                    ? `${literals} color literals outside the token source, at most ${config.colorLiterals} allowed`
                    : `only ${literals} color literals remain; lower \`colorLiterals\` from ${config.colorLiterals}`,
        });
    }

    const justfile = ["justfile", "Justfile", ".justfile"]
        .map((name) => join(root, name))
        .find((path) => existsSync(path));
    if (justfile === undefined || !/^visual-test\b.*:/m.test(readFileSync(justfile, "utf8"))) {
        findings.push({
            code: "VISUAL_TEST_MISSING",
            subject: "P-VERIFY-002",
            message: "no `visual-test` recipe in the justfile",
        });
    }
    if (
        !existsSync(join(root, "tests/visual")) ||
        !listFiles(root, "tests/visual").some((path) => /\.(?:png|webp)$/.test(path))
    ) {
        findings.push({
            code: "VISUAL_BASELINE_MISSING",
            subject: "P-VERIFY-002",
            message: "no baseline images under tests/visual/",
        });
    }
}

/** Check one project checkout against the Columbus project design standard. */
export function checkDesign(root: string): DesignReport {
    const path = DOC_PATHS.find((candidate) => existsSync(join(root, candidate)));
    const findings: Finding[] = [];
    if (path === undefined) {
        return {
            mode: "warn",
            excepted: [],
            findings: [
                {
                    code: "DESIGN_MISSING",
                    subject: "design.md",
                    message: `expected ${DOC_PATHS.join(" or ")}`,
                },
            ],
        };
    }
    const doc = readFileSync(join(root, path), "utf8");
    const agents = join(root, "AGENTS.md");
    if (!existsSync(agents) || !readFileSync(agents, "utf8").includes(path)) {
        findings.push({
            code: "AGENTS_LINK_MISSING",
            subject: "AGENTS.md",
            message: `must link to ${path}`,
        });
    }
    for (const section of SECTIONS) {
        const text = sectionText(doc, section);
        if (text === null || text.trim() === "") {
            findings.push({
                code: "SECTION_MISSING",
                subject: section,
                message: `${path} needs a non-empty "## ${section}" section`,
            });
        }
    }
    const config = parseConfig(doc);
    if (typeof config === "string") {
        findings.push({ code: "CONFIG_INVALID", subject: path, message: config });
        // An unreadable mode must not silently turn enforcement off.
        return { mode: "enforce", findings, excepted: [] };
    }
    checkProject(root, doc, config, findings);

    const approved = new Set<string>();
    for (const [subject = "", , reason = "", date = ""] of tableRows(
        sectionText(doc, "Exceptions") ?? "",
        "Rule",
    )) {
        if (reason !== "" && /^\d{4}-\d{2}-\d{2}$/.test(date)) approved.add(subject);
        else {
            findings.push({
                code: "EXCEPTION_UNAPPROVED",
                subject,
                message: "needs a reason and the date the owner approved it (YYYY-MM-DD)",
            });
        }
    }
    const isExcepted = (finding: Finding): boolean =>
        finding.code !== "EXCEPTION_UNAPPROVED" && approved.has(finding.subject);
    return {
        mode: config.mode,
        findings: findings.filter((finding) => !isExcepted(finding)),
        excepted: findings.filter(isExcepted),
    };
}

function main(args: readonly string[]): number {
    if (args.includes("--version")) {
        console.log(DESIGN_CHECK_VERSION);
        return 0;
    }
    const unknown = args.find((arg) => arg.startsWith("-") && arg !== "--enforce");
    if (unknown !== undefined) {
        console.error(`unknown option ${unknown}; usage: design-check [--enforce] [root]`);
        return 2;
    }
    const root = args.find((arg) => !arg.startsWith("-")) ?? ".";
    const report = checkDesign(root);
    const enforce = report.mode === "enforce" || args.includes("--enforce");
    for (const { code, subject, message } of report.findings) {
        console.log(`${enforce ? "error" : "warn"} ${code} ${subject}: ${message}`);
    }
    for (const { code, subject } of report.excepted) {
        console.log(`excepted ${code} ${subject}`);
    }
    console.log(
        `design-check ${DESIGN_CHECK_VERSION}: ${report.findings.length} finding(s), ${enforce ? "enforced" : "warn only"}`,
    );
    return enforce && report.findings.length > 0 ? 1 : 0;
}

if ((process.argv[1] ?? "").endsWith("design-check.ts")) process.exit(main(process.argv.slice(2)));
