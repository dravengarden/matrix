import { Typography } from "@mui/material";
import { useEffect, useState, useSyncExternalStore } from "react";
import { closeAuthenticationBrowser, openAuthenticationUrl } from "../openExternal";
import { ConfirmSheet } from "../Sheet";
import { type CardeaReview, currentCardeaReview, subscribeCardeaReview } from "./cardeaReview";

/** Asks for a Cardea approval and closes by itself once it is decided. */
export function CardeaReviewDialog(): React.JSX.Element | null {
  const review = useSyncExternalStore(subscribeCardeaReview, currentCardeaReview, () => null);
  return review ? <OpenReview key={review.url} review={review} /> : null;
}

function OpenReview({ review }: { review: CardeaReview }): React.JSX.Element {
  const [opened, setOpened] = useState(false);
  // The in-app browser sheet has no other reason to stay once this is decided.
  useEffect(() => (opened ? closeAuthenticationBrowser : undefined), [opened]);
  return (
    <CardeaReviewView
      opened={opened}
      onOpen={() => {
        setOpened(true);
        openAuthenticationUrl(review.url);
      }}
      onCancel={review.cancel}
    />
  );
}

export function CardeaReviewView({
  opened,
  onOpen,
  onCancel,
}: {
  opened: boolean;
  onOpen: () => void;
  onCancel: () => void;
}): React.JSX.Element {
  return (
    <ConfirmSheet
      open
      onClose={onCancel}
      title="Approve in Cardea"
      confirm={{ label: opened ? "Open Cardea again" : "Open Cardea", onConfirm: onOpen }}
    >
      <Typography variant="body2" role="status">
        {opened
          ? "Waiting for your approval. Matrix saves the change as soon as you approve it."
          : "This change needs your approval in Cardea. Matrix saves it as soon as you approve."}
      </Typography>
    </ConfirmSheet>
  );
}
