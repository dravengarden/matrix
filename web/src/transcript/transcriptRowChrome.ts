import { UI_ICON, UI_SPACE, uiIconDesignPx, uiSize } from "../ui/tokens/designTokens";

// The transcript's glyph spine starts at the row's content edge (inside the
// reading gutter). Preserve the dense ToolCard lane on both products.
const inset = uiSize(UI_SPACE.sm);
const size = UI_ICON.md;
const gap = uiSize(7);
const perimeter = "1px"; // Tool/adverse cards reserve this physical hairline.

export const TRANSCRIPT_LEADING = {
  inset,
  size,
  gap,
  perimeter,
  cardInset: `calc(${inset} - ${perimeter})`,
  textOffset: `calc(${size} + ${gap})`,
  dot: uiSize(5),
  // Provider artwork keeps a slightly smaller optical size inside the
  // functional glyph square; on Mobile it scales with the reading font too.
  brandPx: uiIconDesignPx("sm"),
  brandSize: UI_ICON.sm,
} as const;

// Explicit SVG boxes also bypass browser minimum-font-size clamping.
export const TRANSCRIPT_GLYPH_ICON_SX = { fontSize: size, width: size, height: size } as const;
export const TRANSCRIPT_BRAND_ICON_SX = {
  fontSize: TRANSCRIPT_LEADING.brandSize,
  width: TRANSCRIPT_LEADING.brandSize,
  height: TRANSCRIPT_LEADING.brandSize,
} as const;

export const TRANSCRIPT_THOUGHT_LINE_BOX = "--matrix-thought-line-box";

export const TRANSCRIPT_GLYPH_BOX_SX = {
  display: "inline-flex",
  alignItems: "center",
  justifyContent: "center",
  width: size,
  height: size,
  flexShrink: 0,
  "& > .MuiSvgIcon-root": TRANSCRIPT_GLYPH_ICON_SX,
} as const;

// The box inherits the first line's type/leading. Balanced block margins
// give it exactly one line's layout height, even if the glyph is taller than
// the text. No baseline dependence on the glyph (SVG, dot, brand or spinner).
export const TRANSCRIPT_FIRST_LINE_GLYPH_SX = {
  ...TRANSCRIPT_GLYPH_BOX_SX,
  alignSelf: "start",
  marginBlock: `calc((1lh - ${size}) / 2)`,
} as const;

// Mobile same-tool group spine: a hairline centred in the glyph column that
// threads the heading glyph and each child's status dot. Callers position it
// vertically inside a clipping, positioned glyph box.
export const TOOL_GROUP_RAIL_SX = {
  content: '""',
  position: "absolute",
  left: "50%",
  width: "1px",
  transform: "translateX(-50%)",
  bgcolor: "divider",
  pointerEvents: "none",
} as const;
