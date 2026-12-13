import type { SessionMeta } from "../../protocol";
import { useSessionContextSettingsStore } from "../../useSessionContextSettingsStore";
import { useSettingsForkPlan } from "../../ForkPointPicker";

export function useRunConfigFork(
  sessionId: string,
  session: SessionMeta | undefined,
  changes: readonly { configId: string; value: string | boolean }[],
  onClose: () => void,
) {
  const { machines, queued } = useSessionContextSettingsStore(sessionId);
  const source = session;
  // An absent session cannot fork; keep the hook order stable while it loads.
  const plan = useSettingsForkPlan({
    session: source ?? {
      id: sessionId,
      provider: "",
      provider_account_id: "",
      status: "exited",
      cwd: "",
      title: "",
    },
    machines,
    supportsWorkspaceMode: false,
    sourceAccount: source?.provider_account_id || "default",
    provider: source?.provider ?? "",
    account: source?.provider_account_id || "default",
    preset: undefined,
    inheritSettings: true,
    overrides: Object.fromEntries(changes.map(({ configId, value }) => [configId, value])),
    copyUncommitted: false,
    queued,
    selectedTurn: null,
    onForked: onClose,
  });
  return { available: Boolean(source && !plan.forkWaits), run: plan.executeFork };
}
