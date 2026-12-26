import { Refusal, type T_Answer, type T_Command } from "./contract.generated.ts";
import { preferences, rank, routing } from "./ranking.ts";
import { rounds } from "./rounds.ts";
import { outcome } from "./outcome.ts";
import { display, line } from "./text.ts";
import { tasks } from "./tasks.ts";

export function view(command: T_Command): T_Answer | Refusal {
  const input = command.facts[0];
  if (input === undefined || command.facts.length !== 1) return new Refusal();
  switch (input.tag) {
    case "preferences":
      return preferences(input);
    case "rank":
      return rank(input);
    case "routing":
      return routing(input);
    case "rounds":
      return rounds(input);
    case "outcome":
      return outcome(input);
    case "display":
      return display(input);
    case "review_line":
      return line(input);
    case "tasks":
      return tasks(input);
  }
}
