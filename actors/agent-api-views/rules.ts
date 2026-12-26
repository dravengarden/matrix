import { decodeState, type T_Command, type T_State, type Refusal } from "./contract.generated";
import { transcript } from "./events";
import { problem, help } from "./help";
import { plan } from "./plan";

export function render(command: T_Command): T_State | Refusal {
  switch (command.tag) {
    case "plan":
      return decodeState(plan(command));
    case "events":
      return decodeState(transcript(command));
    case "problem":
      return decodeState(problem(command));
    case "help":
      return decodeState(help(command));
  }
}
