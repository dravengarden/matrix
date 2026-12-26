import { Refusal, type T_Answer, type T_Command } from "./contract.generated.ts";
import { compile } from "./compiler.ts";
import { group, project } from "./cards.ts";

export function view(command: T_Command): T_Answer | Refusal {
  const fact = command.facts[0];
  if (fact === undefined || command.facts.length !== 1) return new Refusal();
  switch (fact.tag) {
    case "compile":
      return compile(fact);
    case "cards":
      return project(fact);
    case "profiles":
      return group(fact);
  }
}
