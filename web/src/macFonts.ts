// Chrome on macOS draws the system stacks of this app in other fonts than
// Safari and the Matrix app for Mac (WebKit):
//
// - It has no `ui-monospace` and no access to the system's SF Mono, so labels
//   fell to Menlo, which has no medium weight and became bold.
// - From a device size of 17 px, which is every label on a Retina screen, it
//   adds synthetic bold to a fallback font for the weights 501-589. The label
//   weight is 540, and `font-synthesis-weight` does not stop it.
//
// These rules give Chrome the same Chinese font and a monospace font with the
// width and height of SF Mono. SF Mono itself may not be shipped; when it is
// installed, it is used. Every rule takes a name that our stacks already hold
// and that a Mac does not have, so no stack changes and the Latin text stays
// in the system font. The monospace font (Roboto Mono, the nearest of fourteen
// by its picture) is part of this module: it is there before the first label,
// so no text moves.
import robotoMono from "./assets/roboto-mono-latin.woff2?inline";

const HAN = "U+2E80-9FFF,U+F900-FAFF,U+FE30-FE4F,U+FF00-FFEF,U+20000-3FFFF";
const NOT_HAN = "U+0-2E7F";
/** Weights, the PingFang face WebKit takes for them, the SF Mono face. The
 *  parts of one family need the same weights: Chrome picks one set of weights
 *  and looks for every character in it. */
const WEIGHTS = [
  ["1 450", "Regular", "Regular"],
  ["451 589", "Medium", "Medium"],
  ["590 650", "Medium", "Semibold"],
  ["651 1000", "Semibold", "Bold"],
] as const;

/** `ui-monospace` is a keyword for newer versions of Chrome, which do not match
 *  it with a rule and go on to the next name. Our stacks have one of these. */
const MONO = ["ui-monospace", "SF Mono", "SFMono-Regular"];

const face = (family: string, weight: string, src: string, more: string): string =>
  `@font-face{font-family:"${family}";font-weight:${weight};src:${src};${more}}`;

export function macFontRules(sfMono: boolean, mono: string): string {
  return WEIGHTS.flatMap(([weight, pingFang, own]) => [
    // WebKit sets Chinese 0.6 % tighter.
    ...["Segoe UI", ...MONO].map((family) =>
      face(family, weight, `local("PingFangSC-${pingFang}")`, `size-adjust:99.4%;unicode-range:${HAN}`)),
    ...MONO.flatMap((family) => sfMono
      ? [face(family, weight, `local("SFMono-${own}")`, `unicode-range:${NOT_HAN}`)]
      : [face(family, weight, `url("${mono}") format("woff2")`,
          "size-adjust:103%;ascent-override:93.9%;descent-override:20.5%;line-gap-override:0%;unicode-range:U+20-7E,U+A0-FF,U+2013-2026"),
        // It has no arrows. The regular ones of Menlo are as light as those of SF Mono.
        face(family, weight, `local("Menlo-Regular")`, "size-adjust:102.7%;unicode-range:U+2190-21FF")]),
  ]).join("\n");
}

/** Only Chromium has this object. Chrome on an iPhone is WebKit. */
export const chromiumOnMac = (of: object): boolean =>
  (of as { userAgentData?: { platform?: string } }).userAgentData?.platform === "macOS";

function hasSfMono(): boolean {
  const pen = document.createElement("canvas").getContext("2d");
  const width = (font: string): number | undefined => {
    if (!pen) return undefined;
    pen.font = `100px ${font}`;
    return pen.measureText("matrix").width;
  };
  return width('"SF Mono", Menlo') !== width("Menlo");
}

export function installMacFonts(): void {
  if (!chromiumOnMac(navigator)) return;
  const sfMono = hasSfMono();
  const rules = document.createElement("style");
  rules.textContent = macFontRules(sfMono, robotoMono);
  document.head.append(rules);
}
