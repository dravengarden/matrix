import { configuration_presets as antigravity } from "../../../plugins/antigravity/provider.json";
import { configuration_presets as codex } from "../../../plugins/codex/provider.json";
import type { OptionResponse } from "../api/agents";
import { heldReason, newServiceOnly } from "./serviceFunctions";

interface Preset {
  readonly values: {
    readonly model: string;
    readonly reasoning_effort?: string;
    readonly thought_level?: string;
  };
}
const PRESETS: Readonly<Record<string, readonly Preset[]>> = { codex, antigravity };

/** The new Matrix has no Provider catalog. Its page brings the choices of the
 * same presets and adds what the workers named. */
export function withBundledChoices(answer: OptionResponse): OptionResponse {
  if (!newServiceOnly() || heldReason("create.options")) return answer;
  return {
    runtimes: answer.runtimes.map((runtime) => ({
      ...runtime,
      backends: runtime.backends.map((backend) => ({
        ...backend,
        choices: [
          ...(PRESETS[runtime.id] ?? []).map(({ values }) => ({
            model: values.model,
            effort: values.reasoning_effort ?? values.thought_level ?? null,
          })),
          ...backend.choices,
        ],
      })),
    })),
  };
}
