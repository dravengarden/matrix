import {
  decodeAnswer,
  Refusal,
  type T_Answer,
  type T_Command,
  type T_Summary,
  type T_Hover,
} from "./contract.generated.ts";

function summary({ files }: T_Summary): T_Answer | Refusal {
  let observed = 0;
  let stale = false;
  let current = true;
  const counts = { error: 0, warning: 0, information: 0, hint: 0 };
  for (const file of files) {
    if (file.counts === undefined) continue;
    observed++;
    stale ||= file.state === "stale";
    current &&= file.state === "document_current";
    for (const severity of ["error", "warning", "information", "hint"] as const)
      counts[severity] += file.counts[severity];
  }
  const state =
    observed === 0
      ? "unobserved"
      : observed < files.length
        ? "partial"
        : stale
          ? "stale"
          : current
            ? "document_current"
            : "last_observed";
  return decodeAnswer({
    tag: "summary",
    value: {
      coverage: "agent_observed_files",
      state,
      tracked: files.length,
      observed,
      counts: observed === 0 ? null : counts,
      files,
    },
  });
}

// All access checks, snapshot matching and source state are supplied by Rust.
function hover(input: T_Hover): T_Answer | Refusal {
  let left = 2000;
  let truncated = input.contents.length > 8;
  function shorten(value: string, limit: number): string {
    const chars = Array.from(value);
    truncated ||= chars.length > limit;
    return chars.slice(0, limit).join("");
  }
  const contents = input.contents.slice(0, 8).map((block) => {
    const text = shorten(block.text, left);
    left -= Array.from(text).length;
    const language = block.language === null ? null : shorten(block.language, 64);
    return { text, language, markdown: block.markdown };
  });
  const value = {
    path: input.path,
    state: "complete",
    precision: "language_server",
    bufferSnapshot: input.bufferSnapshot,
    contents,
    truncated,
  };
  if (new TextEncoder().encode(JSON.stringify(value)).length > 12288)
    return decodeAnswer({ tag: "unavailable", value: { path: input.path, state: "unavailable" } });
  return decodeAnswer({ tag: "hover", value });
}

export function view(command: T_Command): T_Answer | Refusal {
  const [input] = command.facts;
  if (input === undefined) return new Refusal();
  switch (input.tag) {
    case "summary":
      return summary(input);
    case "hover":
      return hover(input);
  }
}
