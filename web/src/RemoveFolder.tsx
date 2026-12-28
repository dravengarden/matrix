import { Typography } from "@mui/material";
import { InAppRoot } from "./SessionFolderUi";
import { SessionActionConfirmSheet } from "./SessionActionConfirmSheet";
import type { SessionFolder } from "./sessionFolders";
import { removeSessionFolder } from "./store";

/** Deletes one folder of the new Matrix, which has no Trash for folders. */
export function RemoveFolderShell({ folder, onClose }: {
  folder: SessionFolder;
  onClose: () => void;
}): React.JSX.Element {
  return (
    <InAppRoot>
      <SessionActionConfirmSheet
        portal={false}
        open
        onClose={onClose}
        title={`Delete "${folder.name}"?`}
        label="Delete folder"
        pendingLabel="Deleting folder…"
        phase={null}
        onConfirm={(): void => {
          removeSessionFolder(folder.id, true);
          onClose();
        }}
      >
        <Typography variant="body2" color="text.secondary">
          Sessions and folders inside go to the top level. No session is deleted.
        </Typography>
      </SessionActionConfirmSheet>
    </InAppRoot>
  );
}
