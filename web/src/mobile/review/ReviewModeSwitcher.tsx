import { CompareArrowsRounded, FolderOutlined } from "@mui/icons-material";
import { ToggleButton, ToggleButtonGroup } from "@mui/material";
import { useSurfaceProfile } from "../../surface/SurfaceProfile";
import type { SessionMeta } from "../../protocol";
import { serviceMark } from "../../service/serviceFunctions";
import type { ReviewMode } from "./reviewMode";

export function ReviewModeSwitcher({
  mode,
  session,
  onChange,
}: {
  mode: ReviewMode;
  session?: SessionMeta | undefined;
  onChange: (mode: ReviewMode) => void;
}): React.JSX.Element {
  const mobile = useSurfaceProfile().kind !== "desktop";
  return (
    <ToggleButtonGroup
      data-mobile-review-mode-switcher
      aria-label="Switch between Git changes and Worktree files"
      exclusive
      color="primary"
      value={mode}
      onChange={(_, value: ReviewMode | null) => {
        if (value !== null) onChange(value);
      }}
      sx={{
        flex: "0 0 auto",
        ...(mobile ? { borderRadius: "999px", bgcolor: "action.hover" } : {}),
        "& .MuiToggleButton-root": {
          minWidth: 48,
          minHeight: 48,
          p: 1,
          ...(mobile ? { border: 0, borderRadius: "999px", m: 0 } : {}),
        },
        "& .MuiSvgIcon-root": { fontSize: "1.5rem" },
      }}
    >
      <ToggleButton value="git" aria-label="Git changes" {...serviceMark("session.changes", session?.id, session)}>
        <CompareArrowsRounded />
      </ToggleButton>
      <ToggleButton value="files" aria-label="Worktree files" {...serviceMark("session.files", session?.id, session)}>
        <FolderOutlined />
      </ToggleButton>
    </ToggleButtonGroup>
  );
}
