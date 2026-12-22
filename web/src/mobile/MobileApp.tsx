import { useSessionPresence } from "../controlPlane";
import type { Mode as ThemeMode } from "../theme";
import { MobileProductShell } from "./shell/MobileProductShell";

export function MobileApp({
  themeMode,
  onSetThemeMode,
}: {
  themeMode: ThemeMode;
  onSetThemeMode: (mode: ThemeMode) => void;
}): React.JSX.Element {
  useSessionPresence();
  return <MobileProductShell themeMode={themeMode} onSetThemeMode={onSetThemeMode} />;
}
