// Hands the stored press to the adapter with every copy of the text. A row
// written by an older page has none: then every hold which stands is later.
import * as command from "./src/queueMutationCommand";
import { newServiceOnly } from "./src/auth/probeLater";

export * from "./src/queueMutationCommand";

export const buildQueueMutationCommand: typeof command.buildQueueMutationCommand = (session, mutation, ...rest) => {
  const built = command.buildQueueMutationCommand(session, mutation, ...rest);
  if (!newServiceOnly() || (built?.type !== "submit" && built?.type !== "activate_draft")) return built;
  const { press } = mutation.args as { press?: unknown };
  return { ...built, press: press ?? {} } as typeof built;
};
