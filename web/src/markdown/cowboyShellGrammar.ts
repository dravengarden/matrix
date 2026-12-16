import { PrismAsyncLight as SyntaxHighlighter } from "react-syntax-highlighter";
import bash from "react-syntax-highlighter/dist/esm/languages/prism/bash";
import json from "react-syntax-highlighter/dist/esm/languages/prism/json";
import { SHELL_COMMENT_PATTERN, SHELL_SYNTAX_LANGUAGE } from "../shellLanguage";

// Extend Prism's Bash grammar inside the already-lazy Markdown bundle. Tool
// cards only import SHELL_SYNTAX_LANGUAGE, so this semantic enhancement never
// pulls the highlighter into the eager application chunk.
function cowboyShell(prism: Parameters<typeof bash>[0]): void {
  bash(prism);
  json(prism);
  const languages = (prism as {
    languages: Record<string, unknown>;
  }).languages as Record<string, unknown> & {
    extend(language: string, redef: Record<string, unknown>): Record<string, unknown>;
    insertBefore(
      language: string,
      before: string,
      insert: Record<string, unknown>,
    ): Record<string, unknown>;
  };
  languages[SHELL_SYNTAX_LANGUAGE] = languages.extend("bash", {});
  // Prism's stock Bash grammar treats any `#` outside the few string shapes it
  // recognizes as a comment. Shell comments, however, only begin where a new
  // word may start. Keep URI/flake fragments such as `.#packages.x86_64-linux`
  // and `https://host/#fragment` as ordinary arguments while retaining real
  // comments after whitespace or a control operator.
  (languages[SHELL_SYNTAX_LANGUAGE] as Record<string, unknown>).comment = {
    pattern: SHELL_COMMENT_PATTERN,
    lookbehind: true,
    greedy: true,
  };
  languages.insertBefore(SHELL_SYNTAX_LANGUAGE, "string", {
    "shell-path": {
      // Conservative unquoted paths only. Quoted values remain owned by the
      // Bash string grammar, avoiding false path styling in regexes and URLs.
      pattern: /(^|[\s=])(?:~|\.{1,2})?\/(?:[^\s'";&|<>()[\]{}]+\/?)+/gm,
      lookbehind: true,
      alias: "shell-resource-path",
    },
    "quoted-shell-path": {
      // Pure quoted paths are common arguments. Keep the quote characters in
      // Bash's visual language and style only the resource identity inside.
      pattern: /((['"]))(?:~|\.{1,2})?\/(?:\\.|(?!\2)[^\\\r\n])+(?=\2)/gm,
      lookbehind: true,
      greedy: true,
      alias: "shell-resource-path",
    },
    "inline-json": {
      // Keep compact JSON in the Bash line, but tokenize the decoded payload
      // as JSON. Quotes that belong to Bash still remain outside this token;
      // larger structures are promoted to their own JSON frame by the shell
      // AST/complexity pass before Markdown is reached.
      pattern:
        /((['"])\s*)(?:\{(?=(?:\\.|(?!\2)[^\\\r\n])*"(?:\\.|(?!\2)[^\\\r\n])*"\s*:)|\[)(?:\\.|(?!\2)[^\\\r\n])+(?=\2)/gm,
      lookbehind: true,
      greedy: true,
      inside: languages.json as Record<string, unknown>,
      alias: "embedded-json-inline",
    },
    "dsl-sed": {
      pattern:
        /((?:^|[;&|]\s*|\n\s*)(?:sudo\s+)?sed\b(?:\s+(?:-{1,2}[\w-]+(?:=[^\s]+)?))*\s+(["']))(?:\\.|(?!\2)[^\\\r\n])+(?=\2)/gm,
      lookbehind: true,
      greedy: true,
      alias: ["dsl-expression", "dsl-sed-expression"],
    },
    "dsl-regex": {
      pattern:
        /((?:^|[;&|]\s*|\n\s*)(?:sudo\s+)?(?:rg|ripgrep|grep|egrep|pgrep|pkill)\b(?:\s+(?:-{1,2}[\w-]+(?:=[^\s]+)?))*\s+(["']))(?:\\.|(?!\2)[^\\\r\n])+(?=\2)/gm,
      lookbehind: true,
      greedy: true,
      alias: ["dsl-expression", "dsl-regex-expression"],
    },
  });
}

(cowboyShell as typeof cowboyShell & { displayName?: string }).displayName =
  SHELL_SYNTAX_LANGUAGE;
SyntaxHighlighter.registerLanguage(SHELL_SYNTAX_LANGUAGE, cowboyShell);

// Markdown images in document order, so the `img` override can find a clicked
// thumbnail's index and the lightbox can page through the whole message's
// images. Only `![alt](url)` syntax — cowboy doesn't enable raw HTML, so there
// are no `<img>` tags to miss.
export function ensureMatrixShellRegistered(): void {
  // Side-effect module: registration ran at module evaluation.
}
