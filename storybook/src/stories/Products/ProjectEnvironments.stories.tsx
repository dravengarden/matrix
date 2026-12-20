import { useState } from "react";
import preview from "../../../.storybook/preview";
import type { EnvironmentDocument } from "../../../../web/src/api/projectEnvironments";
import { CardeaReviewView } from "../../../../web/src/auth/CardeaReviewDialog";
import { EnvironmentRequestView } from "../../../../web/src/projectEnvironments/EnvironmentRequestDialog";
import { ProjectEnvironmentsView } from "../../../../web/src/projectEnvironments/ProjectEnvironmentsSection";

const meta = preview.meta({
  title: "Products/Project environments",
  parameters: { layout: "fullscreen" },
});

const stored: EnvironmentDocument = {
  slug: "matrix",
  revision: 2,
  archived: false,
  payload: { project: "matrix", resources: { memory_mib: 8192 }, env: { OLD_FLAG: "1" } },
};
const request = {
  slug: "matrix",
  revision: 2,
  fields: {
    project: "matrix",
    profile: "heavy-build",
    env: { RUST_LOG: "info,hyper=warn" },
    access: ["cloudflare"],
    write: ["/srv/storage/nvme0/matrix"],
  },
};

function RequestExample() {
  const [done, setDone] = useState(false);
  return (
    <EnvironmentRequestView
      request={request}
      current={stored}
      error=""
      busy={false}
      done={done}
      onApprove={() => setDone(true)}
      onClose={() => setDone(false)}
    />
  );
}
function NoPasskeyExample() {
  return (
    <EnvironmentRequestView
      request={request}
      current={stored}
      error="Cardea has no app passkey for you. In Cardea, open Account, choose Add app passkey, then approve again."
      busy={false}
      done={false}
      inBrowser
      onApprove={() => {}}
      onClose={() => {}}
    />
  );
}
function StaleRequestExample() {
  return (
    <EnvironmentRequestView
      request={{ ...request, revision: 1 }}
      current={stored}
      error=""
      busy={false}
      done={false}
      onApprove={() => {}}
      onClose={() => {}}
    />
  );
}
function SettingsListExample() {
  const [target, setTarget] = useState<EnvironmentDocument>();
  return (
    <ProjectEnvironmentsView
      documents={[stored]}
      loadError=""
      target={target}
      busy={false}
      error=""
      onSelect={setTarget}
      onRemove={() => setTarget(undefined)}
    />
  );
}
function CardeaReviewExample() {
  const [opened, setOpened] = useState(false);
  return (
    <>
      <RequestExample />
      <CardeaReviewView
        opened={opened}
        onOpen={() => setOpened(true)}
        onCancel={() => setOpened(false)}
      />
    </>
  );
}

export const Request = meta.story({ render: () => <RequestExample /> });
export const NoPasskey = meta.story({ render: () => <NoPasskeyExample /> });
export const StaleRequest = meta.story({ render: () => <StaleRequestExample /> });
export const SettingsList = meta.story({ render: () => <SettingsListExample /> });
export const CardeaReview = meta.story({ render: () => <CardeaReviewExample /> });
