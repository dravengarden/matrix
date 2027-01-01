import { DesktopApprovalDockView as Dock, type DesktopApprovalDockViewProps } from "./src/desktop/DesktopApprovalDockView";
import { useStoreSelector } from "./src/store/state";
import { FindQuestion } from "./questionSlot";
export * from "./src/desktop/DesktopApprovalDockView";

export function DesktopApprovalDockView(props: DesktopApprovalDockViewProps) {
  const attention = useStoreSelector(s => s.sessionsById.get(props.sessionId)?.attention);
  return props.approvalTarget === "unavailable" && !props.hidden && (attention?.approvals || attention?.questions)
    ? <Dock {...props}><FindQuestion key={props.sessionId} session={props.sessionId} /></Dock>
    : <Dock {...props} />;
}
