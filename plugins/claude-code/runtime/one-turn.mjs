// Claude Code's documented switch turns its background tasks off. This runtime
// keeps to it for target commands and subagents too: when it is set, nothing
// outlives its turn, so nothing can begin a turn that no prompt asked for.
export const BACKGROUND_OFF = "CLAUDE_CODE_DISABLE_BACKGROUND_TASKS";

export function backgroundOff(environment = process.env) {
  return environment[BACKGROUND_OFF] === "1";
}

export const FOREGROUND_ONLY =
  "Background work is turned off in this session. Run the command in the foreground, with a timeout of up to 10 minutes.";

// A project hook that asks a model, or wakes Claude when it ends, makes a
// request that no prompt asked for. A type nobody knows here could too.
export function hookAsks(hook) {
  return !["command", "http", "mcp_tool"].includes(hook?.type) || hook.asyncRewake === true;
}

export function hookNotice(dropped) {
  if (!dropped.length) return undefined;
  const names = [...new Set(dropped)].slice(0, 16).join(", ").slice(0, 512);
  return `Project hooks left out of this session because they could start Claude requests by themselves: ${names}. A tool they would have reviewed does not run.`;
}

// Native runs a subagent, or continues one, beside the turn that asked for it
// and reports its end as a new turn.
export const BACKGROUND_TOOLS = ["Agent", "SendMessage"];
