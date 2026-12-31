import React from "react";
import { Box } from "@mui/material";
import { CreateDialog } from "@cowboy/web/sessions/CreateSessionDialog";
import { StandaloneBrowserTouch } from "@cowboy/web/standaloneBrowser/StandaloneBrowserTouch";
import LocalDisplay from "../../runtime/LocalBrowserDisplay";
import { SurfaceScope } from "@cowboy/web/surface/SurfaceProfile";
import preview from "../../../.construct/preview";

const meta = preview.meta({
  title: "App/Standalone browser",
});

export const CreateBrowser = meta.story({
  render: () => (
    <CreateDialog open initialVariant="browser" onClose={() => {}} onCreated={() => {}} />
  ),
});

const id = "brw-abc123";
const viewer = {
  generation: 1,
  takeover: false,
  target: {
    machine_id: "ovh",
    instance: { account_id: id, instance_id: "b-1", incarnation: 1 },
  },
};

export const MobileTile = meta.story({
  render: () => (
    <SurfaceScope
      profile={{
        kind: "mobile",
        input: "touch",
        touchCapable: true,
        finePointer: false,
        hover: false,
      }}
    >
      <Box sx={{ display: "flex", height: "100dvh" }}>
        <StandaloneBrowserTouch
          id={id}
          label="Research"
          viewer={viewer}
          Viewer={LocalDisplay}
          touch
          onState={() => {}}
          onEnded={() => {}}
          onNotice={() => {}}
          onHibernate={() => {}}
          onClose={() => {}}
        />
      </Box>
    </SurfaceScope>
  ),
});
