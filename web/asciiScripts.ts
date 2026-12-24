import type { Plugin } from "vite";

/** Write every non-ASCII code unit of a finished script as a `\uXXXX` escape.
 *
 * WebKit keeps an all-ASCII script as the bytes it received. One other
 * character makes it decode the file into a second, 16-bit copy, which it
 * drops 15 s after its last use. The next function that is parsed lazily (a
 * timer after a quiet moment) then waits for the whole file to be decoded
 * again: 40-90 ms for a multi-megabyte chunk, on the main thread.
 *
 * The escape means the same in strings, templates, regular expressions and
 * identifiers. A backslash before the character (`\é`) is an escape of its
 * own and is replaced with it. */
export function asciiScript(code: string): string {
  return code.replace(/(\\*)([\u0080-\uffff])/g, (_match, slashes: string, unit: string) => {
    const kept = slashes.length % 2 === 0 ? slashes : slashes.slice(1);
    return `${kept}\\u${unit.charCodeAt(0).toString(16).padStart(4, "0")}`;
  });
}

type Node = { type?: string; quasi?: { quasis: { value: { raw: string } }[] } };

/** `String.raw` and other tags read the source text itself, where an escape
 * is not the same as the character. */
function rawNonAscii(node: unknown): boolean {
  if (typeof node !== "object" || node === null) return false;
  if (Array.isArray(node)) return node.some(rawNonAscii);
  const { type, quasi } = node as Node;
  if (
    type === "TaggedTemplateExpression" &&
    quasi?.quasis.some(({ value }) => /[\u0080-\uffff]/.test(value.raw))
  ) return true;
  return Object.values(node).some(rawNonAscii);
}

/** Runs on the minified chunks, whose hash already covers their text. */
export function asciiScripts(): Plugin {
  return {
    name: "matrix-ascii-scripts",
    apply: "build",
    // A chunk built before this step has the same text but other bytes.
    augmentChunkHash: () => "ascii-scripts-1",
    generateBundle: {
      order: "post",
      handler(_options, bundle) {
        for (const output of Object.values(bundle)) {
          if (output.type !== "chunk" || !/[\u0080-\uffff]/.test(output.code)) continue;
          if (output.code.includes("`") && rawNonAscii(this.parse(output.code))) {
            this.error(`${output.fileName}: a tagged template holds a non-ASCII character; write it as an escape`);
          }
          output.code = asciiScript(output.code);
        }
      },
    },
  };
}
