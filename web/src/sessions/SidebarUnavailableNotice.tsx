import { Notice } from "../ui/primitives";
import { uiSize } from "../ui/tokens/designTokens";
import { useSidebarUnavailable } from "./useSidebarUnavailable";

/** Above the session list, so that lost folders never look like none. */
export function SidebarUnavailableNotice(): React.JSX.Element | null {
  const notice = useSidebarUnavailable();
  if (notice === null) return null;
  return (
    <Notice tone="warning" title={notice.title} sx={{ m: uiSize(6), flexShrink: 0 }}>
      {notice.body}
    </Notice>
  );
}
