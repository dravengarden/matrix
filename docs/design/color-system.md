# Matrix colour system and themes

Status: design (2026-12-06, updated 2026-12-09), Desktop Cockpit v4. Owner
decisions: every colour Matrix draws comes from one strict semantic token set;
themes are complete, IDE-style colour schemes (VS Code / Zed), switched at
runtime; **Matrix** (dark + light) is the comfortable default theme; the former
lilac default ships beside it as **Lilac Garden** along with thirteen community
families. The pre-migration colour inventory is historical evidence.
Regenerate the current inventory from the repository root with
`nix develop -c bun tools/color-usage-audit.ts /tmp/matrix-color-audit.json`.

## 1. Laws

1. **No colour literals in components.** A component reads semantic tokens
   (`useUiTokens()` / `var(--cb-…)`), never a hex, `rgba()`, MUI palette
   string or `alpha()` of its own. Literals live only in theme definitions
   (`web/src/ui/themes/**`) and the resolver. A guard test (built on
   `tools/color-usage-audit.ts`) fails on new literals elsewhere.
   Exceptions, listed in the guard: Provider brand marks (fixed identity
   colours, §5), raster/SVG assets, and fixtures that render user content.
2. **Semantic, not visual names.** Tokens say what a colour is *for*
   (`text.muted`, `status.warning.fg`, `diff.added.bg`), never what it looks
   like (`purple`, `gray-500`).
3. **A theme is complete.** Every token has a value in every theme, for its
   appearance (dark or light). Themes declare a small palette; everything
   else is derived by the rules in §3, and a theme may override any derived
   token.
4. **Runtime switch, no reload.** The resolved theme is published as CSS
   custom properties on `<html>` (`--cb-surface-canvas`, …). `useUiTokens()`
   returns `var(--cb-…)` references, so switching themes repaints without a
   React re-render; MUI's palette is rebuilt from the resolved values for
   the few MUI internals that need concrete colours.
5. **Contrast is tested.** Every theme passes the contrast matrix in §4 in
   CI; a theme that fails does not ship.
6. **State never depends on hue alone.** Status always pairs colour with a
   glyph (L48); diff pairs colour with `+`/`-` gutter marks.

## 2. Token set

Keys are dotted, Zed/VS Code style. `fg` = text/glyph on the surface it sits
on, `bg` = tinted fill, `border` = tinted edge, `solid` = strong fill,
`onSolid` = text on `solid`.

| Group | Tokens |
|---|---|
| `surface` | `canvas` (app background), `subtle` (sidebar, rails, chrome strips), `panel` (cards, work panes), `elevated` (menus, modals, docks), `inset` (inputs, code wells), `scrim` (modal backdrop) |
| `element` | `hover`, `active` (pressed), `selected`, `selectedHover`, `disabled` |
| `border` | `subtle` (hairlines), `default` (controls, cards), `strong` (emphasis), `specular` (top rim on raised dark controls), `focus` (region focus), `focusItem` (item focus inside a region) |
| `text` | `primary`, `secondary`, `muted`, `disabled`, `placeholder`, `inverse`, `link`, `linkHover` |
| `accent` | `solid`, `solidHover`, `onSolid`, `fg` (accent text/glyphs on surfaces), `bg`, `border`, `focusFill`, `focusHalo` |
| `status.{neutral,info,success,warning,error}` | `fg`, `bg`, `border`, `solid`, `onSolid` |
| `thought` | `solid`, `fg`, `text`, `bg`, `streamingBg`, `settledBg`, `border`, `shimmer` (accent-family reasoning surfaces: ThoughtCard wash, bottom-edge sweep, bulb/step indicator, current-step wash, streaming text crest) |
| `focus` | `ring` (keyboard focus outline) |
| `selection` | `bg`, `fg` (text selection) |
| `highlight` | `match`, `matchActive` (search hits), `mention` |
| `diff.{added,removed,modified}` | `bg`, `fg`, `gutter`, `word` (intra-line emphasis) |
| `editor` | `background`, `gutter`, `lineNumber`, `lineNumberActive`, `lineHighlight`, `selection`, `selectionInactive`, `cursor`, `indentGuide`, `whitespace`, `findMatch`, `findMatchActive`, `bracketMatch` |
| `syntax` | `comment`, `keyword`, `string`, `number`, `constant`, `function`, `type`, `variable`, `property`, `operator`, `punctuation`, `tag`, `attribute`, `regexp`, `escape`, `heading`, `emphasis`, `link`, `invalid` |
| `terminal` | `background`, `foreground`, `cursor`, `selection`, `ansi.{black,red,green,yellow,blue,magenta,cyan,white}` and `ansi.bright*` |
| `scrollbar` | `thumb`, `thumbHover`, `track` |
| `chart` | `series1`…`series8`, `grid`, `axis` |
| `keycap` | `bg`, `border`, `fg`, `activeBg`, `activeBorder`, `activeFg` |
| `shadow` | `control`, `panel`, `overlay` (full box-shadow values) |

Quota and capacity colours are not separate tokens: they map to
`status.success/warning/error` by threshold. Provider brand marks are not
theme tokens (§5).

## 3. Theme definition and derivation

```ts
interface ThemeDefinition {
  id: string;                    // "matrix-dark"
  name: string;                  // "Matrix Dark"
  family: string;                // "Matrix"
  appearance: "dark" | "light";
  source?: { name: string; url: string; license: string }; // community lineage
  palette: {                     // required
    canvas: string; panel: string; elevated: string;
    text: string; textMuted: string; border: string;
    accent: string;
    info: string; success: string; warning: string; error: string;
    thought: string;             // muted accent-family reasoning hue
    syntax: Record<SyntaxKey, string>;
    ansi: Record<AnsiKey, string>;  // 16 colours
  };
  overrides?: Partial<ResolvedTheme>; // any derived token, by key
}
```

Derivation (`resolveTheme(def) → ResolvedTheme`, pure, deterministic, done in
OKLCH so steps look even across hues):

- `surface.subtle` = canvas shifted 2–3% L towards panel; `inset` = canvas
  (dark) / white-ish panel (light); `scrim` = canvas at 66% (dark) / 36%
  (light) alpha.
- `element.hover` = text at 5.5% (dark) / 4% (light) over its surface;
  `active` +2%; `selected` = accent at 16% / 10%; `selectedHover` +4%.
- `border.subtle` / `default` / `strong` = text at 7.5/12/15% (dark) or
  8.5/12/16% (light); `focus` / `focusItem` = accent mixed 48/62% (dark) or
  42/54% (light) with canvas.
- `text.secondary` = text mixed 22% towards canvas; `muted` = palette
  `textMuted`; `disabled` = muted at 60%; `placeholder` = muted.
- `accent.fg` = accent lightened/darkened until it reaches 4.5:1 on panel;
  `bg`/`border` = accent at 15/36% (dark) or 9/28% (light);
  `onSolid` = the better of canvas and white by contrast.
- `status.*` from the palette colour as `accent`, except error and warning:
  their `bg` is a calibrated opaque OKLCH state surface, derived from the
  panel lightness and the native semantic hue (with red/amber separation).
  Their `border` is contrast-adjusted to at least 3:1 against the tint and
  their `fg` is at least 4.5:1 on the tint, including header hover/focus.
  Adverse transcript tool cards use these surfaces directly across the whole
  card, with a 1px semantic perimeter and filled trailing glyph. The secondary
  command summary uses the same semantic foreground. All card states reserve
  the same hairline geometry; completed remains neutral, running retains its
  sweep, and the independent reader cursor paints above the state surface.
  No single-edge status stripe, gradient or second mix of the solid colour.
- `thought.*` from the palette `thought` hue: `solid` = palette colour,
  `bg`/`border` = 15/36% (dark) or 12/28% (light), `fg` lightened/darkened to
  4.5:1 on panel, elevated and its own `bg`, `shimmer` = `fg` stepped ±0.07–0.08
  OKLCH L (lighter on dark, deeper on light) at the same floor. Each theme picks
  a muted member of its own accent hue family (OKLCH hue within 25° of
  `accent.solid`), with lower chroma and a different lightness, chromatic and
  at least ΔE 0.06 from `accent`. Opaque `streamingBg` and `settledBg`
  retain the reasoning hue at low chroma and step away from panel lightness
  by 0.055/0.032 respectively. This avoids inheriting the incidental hue of
  the neutral panel in an OKLCH mix. Foreground contrast includes each
  actual card fill and its composited step wash. The neutral `thought.text`
  is calibrated from secondary text against the same surfaces. Thought surfaces never use `status.info` or
  Provider brand accents; the Provider mark keeps its own asset colours.
  Active work, loading, focus, links and decorative progress use accent
  tokens, not informational blue. Reserve information tones for actual
  informational notices, diagnostic and data-category semantics.
- `diff.added` from `success`, `removed` from `error`, `modified` from
  `info`: `bg` 12%/9%, `word` 26%/20%, `gutter` solid, `fg` = text.
- `editor.*` from canvas/panel/text/accent; `terminal.*` from `ansi`.
- `chart.series1..8` = accent, info, success, warning, error, then syntax
  `type`, `string`, `constant` (de-duplicated by ΔE).
- `keycap.*` from panel/border/text, active from accent.
- `shadow.*`: dark uses black at 32/38/56% with a white 6–7% top rim; light
  uses neutral 6/8/14%.

A theme may override any derived token; overrides are validated by the same
contrast matrix.

## 4. Contrast matrix (CI)

| Pair | Minimum |
|---|---|
| `text.primary` on canvas, subtle, panel, elevated, inset | 7:1 |
| `text.secondary` on the same | 4.5:1 |
| `text.muted` on the same | 3:1 (meta text only; never body copy) |
| `accent.fg`, `text.link` on canvas, subtle, panel and elevated | 4.5:1 |
| `status.*.fg` on panel and elevated | 4.5:1 |
| `status.*.fg` on its own `bg` | 4.5:1 |
| Error/warning tool fill vs neutral panel | ΔE_OK ≥ 0.04 |
| Error vs warning tool fill | OKLCH hue separation ≥ 25° |
| Error/warning perimeter vs its fill | 3:1 |
| Error/warning tool primary and summary text on fill (rest, hover, focus) | 4.5:1 |
| `thought.fg`, `thought.shimmer`, `thought.text` on panel, elevated, actual card fills and composited `thought.bg` | 4.5:1 |
| `accent.onSolid` / `status.*.onSolid` on `solid` | 4.5:1 |
| `focus.ring`, `border.focus` against canvas and panel | 3:1 |
| `syntax.*` (except `comment`, `punctuation`) on `editor.background` | 4.5:1 |
| `syntax.comment`, `syntax.punctuation` on `editor.background` | 3:1 |
| `diff.*.fg` on `diff.*.bg` | 4.5:1 |
| `terminal.ansi.*` (except black/bright black on dark, white on light) on `terminal.background` | 3:1 |
| `selection.fg` on `selection.bg` | 4.5:1 |
| `accent.fg` on `accent.bg` composited over canvas, subtle, panel and elevated | 4.5:1 |
| `keycap.activeFg` on `keycap.activeBg` | 4.5:1 |

Derivation guarantees the text, diff and selection rows: `text.*`, `diff.*.fg` and `selection.fg` move in OKLCH lightness only, as little as needed, until they hold on every listed surface. A palette that already passes is unchanged (Matrix and Lilac Garden resolve identically). Community overrides apply last and are validated like any token, so an upstream colour that fails a row is dropped in favour of the derived one rather than waived; the allowlist stays empty.

## 5. Provider brand marks

Claude (Anthropic clay), Gemini/Antigravity, OpenAI/Codex, Grok, DeepSeek
keep their brand colours in every theme: they are identity, not chrome. A
mark that would fall under 3:1 against the current surface sits on a neutral
`status.neutral.bg` plate instead of being recoloured.

## 6. Themes

Default: **Matrix Operator** (dark + light, ids `matrix-dark` / `matrix-light`)
— derived from the N1 Mini-Console mark with cool graphite chassis surfaces,
emerald-to-mint phosphor accents, and a distinct leaf/olive success tone so
selection and passing status never collide. Two sibling Matrix variants ship
alongside it — **Matrix Rain** (warm CRT pine + phosphor green & amber) and
**Matrix Construct** (neutral stone + quiet jade-teal) — followed by **Lilac
Garden** (the former lilac/violet default) and community themes with upstream
lineage and licence recorded in `source`:

| Family | Variants |
|---|---|
| Matrix | Operator Dark & Light (default), Rain Dark & Light, Construct Dark & Light |
| Lilac Garden | Dark, Light |
| One | Dark, Light (Atom / Zed) |
| GitHub | Dark, Dark Dimmed, Light |
| Tokyo Night | Night, Storm, Day |
| Catppuccin | Mocha, Macchiato, Latte |
| Rosé Pine | Main, Moon, Dawn |
| Gruvbox | Dark, Light |
| Nord | Dark |
| Dracula | Dracula, Alucard (light) |
| Solarized | Dark, Light |
| Everforest | Dark, Light |
| Kanagawa | Wave, Dragon, Lotus |
| Ayu | Dark, Mirage, Light |
| Vitesse | Dark, Light |

## 7. Choosing a theme (UX)

Like VS Code, the mode and the theme are separate: **Mode** = System / Dark /
Light, and two slots, **Dark theme** and **Light theme**; System follows the
OS and switches between the two slots.

- `␣UT` (Interface group → Theme) or Settings → Appearance → a theme row
  opens the **theme picker**: one list, grouped Dark / Light (the current
  appearance first), each row = family glyph swatch strip (canvas, panel,
  text, accent, success, warning, error), name, lineage.
- Moving the cursor **previews live on the whole app** (the app is the
  preview); `Enter` keeps it for that appearance's slot, `Esc` restores the
  previous theme. Typing filters (the fuzzy engine), `Tab` jumps between the
  Dark and Light groups, `J/K` / `^N/^P` move, `gg/G` ends.
- Beside the list a specimen shows what a palette swatch cannot: a code
  block with syntax, a diff hunk, a terminal line, status glyphs, a keycap,
  a selected row and a focus ring — the cases themes most often get wrong.
- The theme picker is also a Command Palette entry ("Theme: …") and every
  theme is searchable by name in `␣␣` (`:theme tokyo`).

Quotes inside inverted (solid accent) bubbles have no fill: a hairline border and 100 % `accent.onSolid` text, which holds ≥ 4.71:1 in every registered theme (a tinted fill drops to 3.24:1).
