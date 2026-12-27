import { GlobalStyles, Tooltip, type Theme } from "@mui/material";
import { useSyncExternalStore } from "react";
import { heldHint, subscribeHeldHint } from "./serviceGuard";

// Named twice: a component may set its own opacity with a class of equal weight.
const direct = "[data-service-later][data-service-later]:not([data-service-region])";
const region = "[data-service-region][data-service-later]";
const inside = `${region} :is(button, a, input, select, textarea, [role='button'], [role='tab'])`;
/** One disabled look for every held control, whatever its own colours are,
 * and a hint even where the component also switched itself off. */
const heldStyles = (theme: Theme) => ({
  // A filter, because some of these controls use opacity to appear on hover.
  [`${direct}, ${inside}`]: {
    cursor: "default",
    filter: `opacity(${theme.palette.action.disabledOpacity})`,
  },
  // One that switched itself off as well keeps its own disabled look.
  [`${direct}.Mui-disabled, ${inside}.Mui-disabled`]: { pointerEvents: "auto", filter: "none" },
});

/** The reason for a held control: on hover, tap, press and keyboard focus. */
export function ServiceHint(): React.JSX.Element {
  const hint = useSyncExternalStore(subscribeHeldHint, heldHint, () => null);
  return (
    <>
      <GlobalStyles styles={heldStyles} />
      {hint?.anchor.isConnected && (
        <Tooltip
          open
          title={
            <span role="status" data-service-reason>
              {hint.name}
              {hint.name && <br />}
              {hint.reason}
            </span>
          }
          slotProps={{ popper: { anchorEl: hint.anchor } }}
        >
          <span hidden />
        </Tooltip>
      )}
    </>
  );
}
