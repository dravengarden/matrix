import type { Status } from "../protocol";
import { useResumeOffer } from "../service/startRetry";
import { submitPrompt } from "./useTranscriptStoreActions";
import {
  ErrorDetails,
  PermissionCard,
  reportedTurnFailures,
  TurnFailureRecoveryView,
} from "./TranscriptRecoveryPrimitives";

export { ErrorDetails, PermissionCard, reportedTurnFailures, TurnFailureRecoveryView };

export function TurnFailureRecovery(props: {
  itemKey: string;
  detail: string | null;
  sessionId: string;
  status: Status;
  provider: string;
}): React.JSX.Element {
  const resume = useResumeOffer(props.sessionId);
  return (
    <TurnFailureRecoveryView
      {...props}
      resume={resume?.text}
      onContinue={(sessionId, prompt) => {
        void submitPrompt(sessionId, prompt);
      }}
    />
  );
}
