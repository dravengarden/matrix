import {
  makePosition,
  Refusal,
  type T_Command,
  type T_Items,
  type T_Rows,
  type T_State,
} from "./contract.generated.ts";

// The host interns family, model and effort names per invocation. Positions
// always refer to its original eligible set, even when preferring another family.
function match(
  items: T_Items,
  rows: T_Rows,
  skipSame: boolean,
  orderedEfforts: boolean,
): number | undefined {
  for (const row of rows) {
    const efforts = orderedEfforts && row.efforts.length > 0 ? row.efforts : [undefined];
    for (const wanted of efforts) {
      const index = items.findIndex((item) =>
        !(skipSame && item.sameFamily) &&
        item.family === row.family &&
        (row.variant === undefined || item.variant === row.variant) &&
        (wanted === undefined
          ? row.efforts.length === 0 || row.efforts.includes(item.effort)
          : item.effort === wanted)
      );
      if (index >= 0) return index;
    }
  }
  return undefined;
}

function first(command: T_Command): number | undefined {
  switch (command.tag) {
    case "reviewers":
      return match(command.items, command.preferred, false, false) ??
        match(command.items, command.fallback, false, false);
    case "models": {
      const skipSame = command.avoidSame && command.items.some((item) => !item.sameFamily);
      const primary = command.contextFirst ? command.context : command.fallback;
      const secondary = command.contextFirst ? command.fallback : command.context;
      return match(command.items, command.preferred, skipSame, false) ??
        match(command.items, primary, skipSame, true) ??
        match(command.items, secondary, skipSame, true);
    }
  }
}

export function rank(command: T_Command): T_State | Refusal {
  const index = first(command);
  if (index === undefined) return { choice: null };
  const choice = makePosition(index);
  return choice instanceof Refusal ? choice : { choice };
}
