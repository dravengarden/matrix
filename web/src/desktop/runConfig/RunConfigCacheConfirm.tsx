import { CacheImpactConfirm, type CacheImpactConfirmProps } from "../../ui/workbench/CacheImpact";
import { PromptModalRoot } from "../prompt/PromptConfirmModal";
import { usePromptConfirmKeys } from "../prompt/usePromptConfirmKeys";

export function RunConfigCacheConfirm(props: CacheImpactConfirmProps) {
  const ref = usePromptConfirmKeys({
    onConfirm: props.onApply,
    onCancel: props.onCancel,
    alternative: props.onFork && !props.forkHeld ? { run: props.onFork } : undefined,
  });
  return (
    <PromptModalRoot nodeRef={ref} onDismiss={props.onCancel}>
      <CacheImpactConfirm {...props} />
    </PromptModalRoot>
  );
}
