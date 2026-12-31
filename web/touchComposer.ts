// The same answer as in src/ComposerTextarea.tsx, without the editor.
import { useSurfaceProfile } from "./src/surface/SurfaceProfile";

export const useTouchComposer = (): boolean => useSurfaceProfile().kind !== "desktop";
