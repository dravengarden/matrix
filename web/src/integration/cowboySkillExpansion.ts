import type { AvailableCommand } from "../protocol";

export const COWBOY_SKILL_COMMANDS: AvailableCommand[] = [
  {
    name: "matrix:review",
    description: "Scoped code review, design review, or read-only analysis with Matrix.",
  },
  {
    name: "matrix:prepare-delegation",
    description: "Prepare a decision-complete, orthogonal delegation plan.",
  },
  {
    name: "matrix:dispatch-plan",
    description: "Execute an approved plan with durable isolated Matrix delegation.",
  },
  {
    name: "matrix:perf",
    description: "Diagnose and fix Matrix performance regressions with measured evidence.",
  },
  {
    name: "matrix:upgrade",
    description:
      "Audit, publish, converge, and roll out Matrix plugins, runtimes, and core components.",
  },
];

const mergedCommands = new WeakMap<AvailableCommand[], AvailableCommand[]>();

export function mergeMatrixSkillCommands(commands: AvailableCommand[]): AvailableCommand[] {
  const cached = mergedCommands.get(commands);
  if (cached) return cached;
  const merged = [
    ...commands.filter(
      (command) =>
        !COWBOY_SKILL_COMMANDS.some(
          (skill) => command.name === skill.name.replace("matrix:", "cowboy:"),
        ),
    ),
    ...COWBOY_SKILL_COMMANDS.filter(
      (skill) => !commands.some((command) => command.name === skill.name),
    ),
  ];
  mergedCommands.set(commands, merged);
  return merged;
}

export function matrixSkillCommand(text: string): RegExpExecArray | null {
  const match = /^\s*\/(?:matrix|cowboy):([\w-]+)(?=\s|$)/u.exec(text);
  return match && COWBOY_SKILL_COMMANDS.some((skill) => skill.name === `matrix:${match[1]}`)
    ? match
    : null;
}

export function expandMatrixSkillCommand(text: string): string {
  const match = matrixSkillCommand(text);
  if (!match) return text;
  const id = match[1];
  const request = text.slice(match[0].length).trimStart();
  return `Use Matrix MCP skill "${id}" (call matrix_read({code:'return await matrix.skills.load("${id}")'}) once and follow its instructions; my explicit requirements below always override defaults).${request ? `\n\n${request}` : ""}`;
}
