// Claude Code's documented switch turns its background tasks off. This runtime
// keeps to it for target commands and subagents too: when it is set, nothing
// outlives its turn, so nothing can begin a turn that no prompt asked for.
export const BACKGROUND_OFF = "CLAUDE_CODE_DISABLE_BACKGROUND_TASKS";

export function backgroundOff(environment = process.env) {
  return environment[BACKGROUND_OFF] === "1";
}

export const FOREGROUND_ONLY =
  "Background work is turned off in this session. Run the command in the foreground, with a timeout of up to 10 minutes.";

// Native runs a subagent, or continues one, beside the turn that asked for it
// and reports its end as a new turn.
export const BACKGROUND_TOOLS = ["Agent", "SendMessage"];
