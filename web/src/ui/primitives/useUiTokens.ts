import { useTheme } from "@mui/material";
import { uiTokenReferences, type MatrixUiTokens } from "../tokens/designTokens";

/** Stable semantic CSS references; no per-component palette computation.
 * Only the compatibility mode flag changes on an appearance change. */
export function useUiTokens(): MatrixUiTokens {
  return uiTokenReferences(useTheme().palette.mode);
}
